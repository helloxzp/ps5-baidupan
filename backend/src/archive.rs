//! 一键解压（`archive` 特性，PS5 版开启）：zip / 7z / rar，支持密码和分卷。
//!
//! 解压到压缩包旁边新建的同名文件夹（已存在则加编号），从不覆盖已有文件；
//! 失败或取消时只删除这次新建的文件夹。每个条目的路径都会检查，写不到目标
//! 文件夹以外（`..`、绝对路径、经由符号链接的目录都会被拒绝）。

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Zip,
    SevenZ,
    Rar,
}

/// 按文件头识别格式（7z 分卷的第一卷 `.7z.001` 也带 7z 文件头）。
pub fn detect(path: &Path) -> Option<Kind> {
    let mut head = [0u8; 8];
    let n = File::open(path).and_then(|mut f| f.read(&mut head)).ok()?;
    let h = &head[..n];
    if h.starts_with(b"PK\x03\x04") || h.starts_with(b"PK\x05\x06") {
        Some(Kind::Zip)
    } else if h.starts_with(b"7z\xBC\xAF\x27\x1C") {
        Some(Kind::SevenZ)
    } else if h.starts_with(b"Rar!\x1A\x07") {
        Some(Kind::Rar)
    } else {
        None
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("需要解压密码")]
    PasswordRequired,
    #[error("解压密码错误")]
    WrongPassword,
    #[error("这是后续分卷，请从第一个分卷（part1）开始解压")]
    NotFirstVolume,
    #[error("分卷不全，缺少：{0}")]
    MissingVolumes(String),
    #[error("空间不足：解压后约 {need} 字节，剩余 {free} 字节")]
    NoSpace { need: u64, free: u64 },
    #[error("压缩包里有不安全的路径，已停止：{0}")]
    UnsafePath(String),
    #[error("已取消")]
    Cancelled,
    #[error("主机进入待机，解压已停止，唤醒后自动重新解压")]
    Standby,
    #[error("不是支持的压缩包（zip / 7z / rar）")]
    Unsupported,
    #[error("{0}")]
    Other(String),
}

impl Error {
    /// 给前端判断用（需要密码时弹出输入框）。
    pub fn code(&self) -> &'static str {
        match self {
            Error::PasswordRequired => "password_required",
            Error::WrongPassword => "wrong_password",
            Error::NotFirstVolume => "not_first_volume",
            Error::MissingVolumes(_) => "missing_volumes",
            Error::NoSpace { .. } => "no_space",
            Error::UnsafePath(_) => "unsafe_path",
            Error::Cancelled => "cancelled",
            Error::Standby => "standby",
            Error::Unsupported => "unsupported",
            Error::Other(_) => "failed",
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Other(crate::common::zh_err(&e))
    }
}

/// 进度：已写出的字节数 / 解压后总字节数。rar 由 UnRAR 自己写文件，
/// 进度取正在写的那个文件的当前大小。
#[derive(Default)]
pub struct Progress {
    pub total: AtomicU64,
    done: AtomicU64,
    current: Mutex<Option<PathBuf>>,
    pub cancel: AtomicBool,
    /// 正在解压到的文件夹（解压期间不许删除 / 改名 / 移走）
    pub dest: Mutex<Option<PathBuf>>,
    /// 压缩包或目标所在的盘待机时不能继续（见 common::storage::standby_ok），主机往待机走时要停
    stop_on_standby: AtomicBool,
    /// 因主机待机停下（见 common::storage::must_stop）
    standby: AtomicBool,
    /// 用户点了取消（待机停下时 cancel 也会被置上，靠这个区分）
    user_cancel: AtomicBool,
}

impl Progress {
    pub fn bytes(&self) -> u64 {
        let writing = self
            .current
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| fs::metadata(p).ok())
            .map_or(0, |m| m.len());
        self.done.load(Ordering::Relaxed) + writing
    }

    fn add(&self, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
        self.tick();
    }

    /// 解压期间同样阻止自动待机（见 downloader::scheduler::TRANSFER_ROUNDS）
    fn tick(&self) {
        use crate::common::storage::NO_STANDBY_ROUNDS;
        use crate::downloader::scheduler::TRANSFER_ROUNDS;
        TRANSFER_ROUNDS.fetch_add(1, Ordering::Relaxed);
        if self.stop_on_standby.load(Ordering::Relaxed) {
            NO_STANDBY_ROUNDS.fetch_add(1, Ordering::Relaxed);
            // 主机往待机走：停下解压、关掉文件（rar 由 UnRAR 看 cancel 停）
            if crate::common::storage::POWER_QUIET.load(Ordering::Relaxed) {
                self.standby.store(true, Ordering::Relaxed);
                self.cancel.store(true, Ordering::Relaxed);
            }
        }
    }

    /// 用户取消
    pub fn request_cancel(&self) {
        self.user_cancel.store(true, Ordering::Relaxed);
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancel_requested(&self) -> bool {
        self.user_cancel.load(Ordering::Relaxed)
    }

    /// 因待机停下后重新开始：清掉进度和停止标记
    pub fn restart(&self) {
        self.done.store(0, Ordering::Relaxed);
        self.standby.store(false, Ordering::Relaxed);
        self.cancel.store(false, Ordering::Relaxed);
    }

    fn check_cancel(&self) -> Result<(), Error> {
        if self.standby.load(Ordering::Relaxed) {
            Err(Error::Standby)
        } else if self.cancel.load(Ordering::Relaxed) {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// 解压 `archive`，返回新建的目标文件夹。
/// 解压到 `into` 指定的 (目录, 文件夹名)，不指定就解到压缩包旁边的同名文件夹；重名时自动加 " (2)"…
pub fn extract(archive: &Path, into: Option<(&Path, &str)>, password: Option<&str>, p: &Progress) -> Result<PathBuf, Error> {
    let kind = detect(archive).ok_or(Error::Unsupported)?;
    if kind == Kind::Rar && is_later_rar_volume(archive) {
        return Err(Error::NotFirstVolume);
    }
    if kind == Kind::Rar {
        let missing = missing_rar_volumes(archive);
        if !missing.is_empty() {
            return Err(Error::MissingVolumes(missing.join("、")));
        }
    }
    let dest = match into {
        Some((dir, name)) => unique_in(dir, name),
        None => unique_dest(archive),
    };
    fs::create_dir(&dest)?;
    *p.dest.lock().unwrap() = Some(dest.clone());
    let ok = crate::common::storage::standby_ok;
    p.stop_on_standby.store(!(ok(archive) && ok(&dest)), Ordering::Relaxed);
    let result = match kind {
        Kind::Zip => extract_zip(archive, &dest, password, p),
        Kind::SevenZ => extract_7z(archive, &dest, password, p),
        Kind::Rar => extract_rar(archive, &dest, password, p),
    };
    match result {
        Ok(()) => Ok(dest),
        // 待机停下的先不删：这个盘这时正要断开，唤醒后由调用方删掉再重解
        Err(Error::Standby) => Err(Error::Standby),
        Err(e) => {
            discard(&dest);
            Err(e)
        }
    }
}

/// 删掉解了一半的文件夹（后台删，取消不用等）
fn discard(dest: &Path) {
    if crate::filesystem::delete::delete(dest).is_err() {
        let dest = dest.to_path_buf();
        std::thread::spawn(move || crate::filesystem::delete::purge(&dest));
    }
}

/// `x.part2.rar` 及以后的分卷（UnRAR 从 part1 开始会自己接上后面的分卷）。
fn is_later_rar_volume(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.strip_suffix(".rar")
        .and_then(|s| s.rsplit_once(".part"))
        .and_then(|(_, n)| n.parse::<u32>().ok())
        .is_some_and(|n| n > 1)
}

/// `X.part01.rar` 同目录下 part1…最大编号之间缺的分卷名（缺在最后的看不出来，
/// 那种由 UnRAR 报打开失败）。
fn missing_rar_volumes(first: &Path) -> Vec<String> {
    let Some((stem, width, have)) = rar_parts(first) else { return Vec::new() };
    let max = have.last().copied().unwrap_or(0);
    (1..=max)
        .filter(|k| !have.contains(k))
        .map(|k| format!("{stem}.part{k:0width$}.rar"))
        .collect()
}

/// `X.part01.rar` → ("X", 编号位数, 同目录下已有的分卷编号)。
fn rar_parts(first: &Path) -> Option<(String, usize, std::collections::BTreeSet<u32>)> {
    let name = first.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = name.to_lowercase();
    let (prefix, num) = lower.strip_suffix(".rar").and_then(|s| s.rsplit_once(".part"))?;
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let want = format!("{prefix}.part");
    let mut have = std::collections::BTreeSet::new();
    if let Ok(dir) = fs::read_dir(first.parent().unwrap_or(Path::new("."))) {
        for e in dir.flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if let Some(k) = n.strip_prefix(&want).and_then(|r| r.strip_suffix(".rar")).and_then(|k| k.parse::<u32>().ok()) {
                have.insert(k);
            }
        }
    }
    Some((name[..prefix.len()].to_string(), num.len(), have))
}


/// 压缩包旁边的同名文件夹：去掉 .zip / .7z(.001) / (.part1).rar，已存在则加 " (2)"…
fn unique_dest(archive: &Path) -> PathBuf {
    unique_in(archive.parent().unwrap_or(Path::new(".")), &folder_name(archive))
}

/// 默认的解压文件夹名：压缩包名去掉 .zip / .7z(.001) / (.part1).rar
pub fn folder_name(archive: &Path) -> String {
    let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = name.to_lowercase();
    let mut stem_len = name.len();
    for suffix in [".7z.001", ".zip", ".7z", ".rar"] {
        if lower.ends_with(suffix) {
            stem_len -= suffix.len();
            break;
        }
    }
    if let Some((s, n)) = lower[..stem_len].rsplit_once(".part") {
        if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) {
            stem_len = s.len();
        }
    }
    match name[..stem_len].trim() {
        "" => "解压".to_string(),
        s => s.to_string(),
    }
}

/// `parent` 里不重名的文件夹：`stem` 已有同名文件或文件夹时依次试 "stem (2)"、"stem (3)"…
fn unique_in(parent: &Path, stem: &str) -> PathBuf {
    let stem = match stem.trim() {
        "" => "解压",
        s => s,
    };
    let mut dest = parent.join(stem);
    let mut i = 2;
    while dest.symlink_metadata().is_ok() {
        dest = parent.join(format!("{stem} ({i})"));
        i += 1;
    }
    dest
}

/// 条目名 → 目标路径：只接受普通的相对路径。
fn safe_join(dest: &Path, name: &str) -> Result<PathBuf, Error> {
    let name = name.replace('\\', "/");
    let mut out = dest.to_path_buf();
    let mut parts = 0;
    for c in Path::new(&name).components() {
        match c {
            Component::Normal(part) => {
                out.push(part);
                parts += 1;
            }
            Component::CurDir => {}
            _ => return Err(Error::UnsafePath(name)),
        }
    }
    if parts == 0 {
        return Err(Error::UnsafePath(name));
    }
    Ok(out)
}

/// 小于这个大小的文件先整个解到内存，交给写盘线程去建
const SMALL_FILE: u64 = 1 << 20;

/// PS5 上建一个文件要等好几毫秒（文件系统同步写元数据），几万个小文件一个一个建只有每秒几 MB。
/// `run` 里通过 `Files::put` 交出的文件，小的交给 2 个写盘线程，大的当场边解边写。
/// 只用 2 个：PS5 建文件基本是排队的，8 个线程只快约 1.5 倍，还曾和 nice -20 一起把主机卡死。
fn with_writers(run: impl FnOnce(&mut Files) -> Result<(), Error>) -> Result<(), Error> {
    const WRITERS: usize = 2;
    let failed: Mutex<Option<io::Error>> = Mutex::new(None);
    let result = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<(PathBuf, Vec<u8>)>(32);
        let rx = std::sync::Arc::new(Mutex::new(rx));
        for _ in 0..WRITERS {
            let rx = rx.clone();
            let failed = &failed;
            s.spawn(move || loop {
                let Ok((path, data)) = rx.lock().unwrap().recv() else { return };
                if let Err(e) = fs::write(&path, &data) {
                    failed.lock().unwrap().get_or_insert(e);
                }
            });
        }
        run(&mut Files { tx, last_parent: None })
    });
    result?;
    failed.into_inner().unwrap().map_or(Ok(()), |e| Err(e.into()))
}

struct Files {
    tx: std::sync::mpsc::SyncSender<(PathBuf, Vec<u8>)>,
    /// 上一个已经建好、检查过的父目录：同一目录下的文件不再重复检查
    last_parent: Option<PathBuf>,
}

impl Files {
    /// 解出 `out`：`size` 是压缩包里登记的大小
    fn put(&mut self, r: &mut dyn Read, size: u64, dest_real: &Path, out: PathBuf, p: &Progress) -> Result<(), Error> {
        self.prepare(dest_real, &out)?;
        if size > SMALL_FILE {
            return write_file(r, &out, size, p);
        }
        let mut data = Vec::with_capacity(size as usize);
        r.take(SMALL_FILE + 1).read_to_end(&mut data)?;
        if data.len() as u64 > size {
            return Err(size_mismatch(&out));
        }
        self.send(out, data, p)
    }

    /// 建好 `out` 的父目录（同一目录只检查一次）
    fn prepare(&mut self, dest_real: &Path, out: &Path) -> Result<(), Error> {
        let parent = out.parent().unwrap_or(dest_real);
        if self.last_parent.as_deref() != Some(parent) {
            prepare_parent(dest_real, out)?;
            self.last_parent = Some(parent.to_path_buf());
        }
        Ok(())
    }

    /// 解好的小文件交给写盘线程
    fn send(&mut self, out: PathBuf, data: Vec<u8>, p: &Progress) -> Result<(), Error> {
        p.add(data.len() as u64);
        self.tx.send((out, data)).map_err(|_| Error::Other("写盘线程已退出".into()))
    }
}

fn size_mismatch(out: &Path) -> Error {
    Error::Other(format!("压缩包损坏：{} 实际大小和登记的不符", out.display()))
}

/// 建好父目录，并确认它（解析符号链接后）仍在目标文件夹里。
fn prepare_parent(dest_real: &Path, out: &Path) -> Result<(), Error> {
    let parent = out.parent().unwrap_or(dest_real);
    fs::create_dir_all(parent)?;
    if !parent.canonicalize()?.starts_with(dest_real) {
        return Err(Error::UnsafePath(out.display().to_string()));
    }
    Ok(())
}

fn check_space(dest: &Path, need: u64) -> Result<(), Error> {
    match free_space(dest) {
        Some(free) if free < need => Err(Error::NoSpace { need, free }),
        _ => Ok(()),
    }
}

fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some(s.f_bavail as u64 * s.f_frsize as u64)
}

/// 边解边写：写盘交给 write_behind 的线程，解码不用等每一块写完（同 rar）
fn write_file(r: &mut dyn Read, out: &Path, size: u64, p: &Progress) -> Result<(), Error> {
    let mut buf = vec![0u8; 1 << 20];
    let file = File::create(out)?;
    crate::common::bfs_reserve(&file, out, size);
    let (decoded, written) = write_behind(file, |sink| -> Result<(), Error> {
        loop {
            p.check_cancel()?;
            let n = r.read(&mut buf)?;
            if n == 0 || !sink(&buf[..n]) {
                return Ok(());
            }
            p.add(n as u64);
        }
    });
    decoded?;
    Ok(written?)
}

// ---------------- zip ----------------

fn extract_zip(path: &Path, dest: &Path, password: Option<&str>, p: &Progress) -> Result<(), Error> {
    let zip_err = |e: zip::result::ZipError| match e {
        zip::result::ZipError::UnsupportedArchive(m) if m == zip::result::ZipError::PASSWORD_REQUIRED => {
            Error::PasswordRequired
        }
        zip::result::ZipError::InvalidPassword => Error::WrongPassword,
        zip::result::ZipError::Io(e) => e.into(),
        e => Error::Other(format!("zip 压缩包损坏或格式不支持（{e}）")),
    };
    let mut z = zip::ZipArchive::new(SeekBuf::new(File::open(path)?)).map_err(zip_err)?;
    let mut total = 0;
    for i in 0..z.len() {
        total += z.by_index_raw(i).map_err(zip_err)?.size();
    }
    p.total.store(total, Ordering::Relaxed);
    check_space(dest, total)?;
    let dest_real = dest.canonicalize()?;
    with_writers(|files| {
        for i in 0..z.len() {
            p.check_cancel()?;
            let mut f = match password {
                Some(pw) => z.by_index_decrypt(i, pw.as_bytes()).map_err(zip_err)?,
                None => z.by_index(i).map_err(zip_err)?,
            };
            let out = safe_join(&dest_real, &zip_name(f.name_raw()))?;
            if f.is_dir() {
                fs::create_dir_all(&out)?;
                continue;
            }
            let size = f.size();
            files.put(&mut f, size, &dest_real, out, p)?;
        }
        Ok(())
    })
}

/// 4 MB 读缓冲，seek 到缓冲里的位置不丢缓冲。PS5 上小块读很慢（解码器每次只要 32 KB），
/// 而 zip 每个文件都要 seek 一次，std 的 BufReader 一 seek 就清空缓冲。
struct SeekBuf {
    r: io::BufReader<File>,
    pos: u64,
}

impl SeekBuf {
    fn new(f: File) -> Self {
        SeekBuf { r: io::BufReader::with_capacity(4 << 20, f), pos: 0 }
    }
}

impl Read for SeekBuf {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.r.read(buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SeekBuf {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let to = match from {
            SeekFrom::Start(p) => p,
            SeekFrom::Current(d) => self.pos.checked_add_signed(d).ok_or(io::ErrorKind::InvalidInput)?,
            SeekFrom::End(_) => {
                self.pos = self.r.seek(from)?;
                return Ok(self.pos);
            }
        };
        self.r.seek_relative(to as i64 - self.pos as i64)?; // 在缓冲里就只移指针
        self.pos = to;
        Ok(to)
    }
}

/// zip 文件名：UTF-8，否则按 GBK（国内 Windows 打的包常见）。
fn zip_name(raw: &[u8]) -> String {
    match std::str::from_utf8(raw) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::GBK.decode(raw).0.into_owned(),
    }
}

// ---------------- 7z ----------------

fn extract_7z(path: &Path, dest: &Path, password: Option<&str>, p: &Progress) -> Result<(), Error> {
    let sz_err = |e: sevenz_rust2::Error| match e {
        sevenz_rust2::Error::PasswordRequired => Error::PasswordRequired,
        sevenz_rust2::Error::MaybeBadPassword(_) => Error::WrongPassword,
        e => Error::Other(format!("7z 压缩包损坏或格式不支持（{e}）")),
    };
    let pw = password.map(sevenz_rust2::Password::new).unwrap_or_else(sevenz_rust2::Password::empty);
    let mut reader = sevenz_rust2::ArchiveReader::new(Volumes::open(path)?, pw).map_err(sz_err)?;
    let total = reader.archive().files.iter().filter(|e| !e.is_directory()).map(|e| e.size()).sum();
    p.total.store(total, Ordering::Relaxed);
    check_space(dest, total)?;
    let dest_real = dest.canonicalize()?;
    with_writers(|files| {
    let mut failure = None;
    reader
        .for_each_entries(|entry, data| {
            let step = (|| {
                p.check_cancel()?;
                if entry.is_anti_item() {
                    return Ok(());
                }
                let out = safe_join(&dest_real, entry.name())?;
                if entry.is_directory() {
                    fs::create_dir_all(&out)?;
                    return Ok(());
                }
                files.put(data, entry.size(), &dest_real, out, p)
            })();
            match step {
                Ok(()) => Ok(true),
                Err(e) => {
                    failure = Some(e);
                    Ok(false)
                }
            }
        })
        .map_err(sz_err)?;
    failure.map_or(Ok(()), Err)
    })
}

/// `x.7z.001`, `x.7z.002`… 串成一个可 Seek 的流；其他文件就是它自己。
struct Volumes {
    parts: Vec<(File, u64)>,
    pos: u64,
    len: u64,
}

impl Volumes {
    fn open(path: &Path) -> io::Result<Self> {
        let name = path.to_string_lossy();
        let paths: Vec<PathBuf> = match name.strip_suffix(".001") {
            Some(base) => (1..)
                .map(|i| PathBuf::from(format!("{base}.{i:03}")))
                .take_while(|p| p.is_file())
                .collect(),
            None => vec![path.to_path_buf()],
        };
        let mut parts = Vec::new();
        for p in paths {
            let f = File::open(&p)?;
            let len = f.metadata()?.len();
            parts.push((f, len));
        }
        let len = parts.iter().map(|(_, l)| l).sum();
        Ok(Volumes { parts, pos: 0, len })
    }
}

impl Read for Volumes {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut start = 0;
        for (f, len) in &mut self.parts {
            if self.pos < start + *len {
                let offset = self.pos - start;
                f.seek(SeekFrom::Start(offset))?;
                let want = buf.len().min((*len - offset) as usize);
                let n = f.read(&mut buf[..want])?;
                self.pos += n as u64;
                return Ok(n);
            }
            start += *len;
        }
        Ok(0)
    }
}

impl Seek for Volumes {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::End(n) => self.len as i128 + n as i128,
            SeekFrom::Current(n) => self.pos as i128 + n as i128,
        };
        if pos < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = pos as u64;
        Ok(self.pos)
    }
}

// ---------------- rar ----------------

fn extract_rar(path: &Path, dest: &Path, password: Option<&str>, p: &Progress) -> Result<(), Error> {
    use unrar_ng::error::Code;
    let rar_err = |e: unrar_ng::error::UnrarError| match e.code {
        Code::MissingPassword => Error::PasswordRequired,
        Code::BadPassword => Error::WrongPassword,
        // RAR4 没有密码校验，密码错时表现为数据校验失败
        Code::BadData if password.is_some() => Error::WrongPassword,
        Code::EOpen => Error::Other("rar: 打不开压缩包或后续分卷（分卷不全？）".into()),
        Code::BadData => Error::Other("rar 数据校验出错，压缩包可能下载时坏了，可以先验证完整性".into()),
        Code::BadArchive | Code::UnknownFormat => Error::Other("不是有效的 rar 压缩包，或者已经损坏".into()),
        Code::NoMemory | Code::LargeDict => Error::Other("内存不够，解不了这个 rar".into()),
        Code::ECreate => Error::Other("rar: 创建文件失败（文件名不合法或没有权限？）".into()),
        Code::EWrite => Error::Other("rar: 写入失败（磁盘满了？）".into()),
        Code::ERead => Error::Other("rar: 读取失败（磁盘出错？）".into()),
        _ => Error::Other(format!("rar 解压出错（{e}）")),
    };
    let open = || match password {
        Some(pw) => unrar_ng::Archive::with_password(path, pw),
        None => unrar_ng::Archive::new(path),
    };
    let mut total = 0;
    for entry in open().open_for_listing().map_err(rar_err)? {
        let entry = entry.map_err(rar_err)?;
        if entry.is_file() {
            total += entry.unpacked_size;
        }
    }
    p.total.store(total, Ordering::Relaxed);
    check_space(dest, total)?;
    let dest_real = dest.canonicalize()?;
    unpack_rar(open().open_for_processing().map_err(rar_err), &dest_real, p, &rar_err)
}

/// 调 `run(sink)`，sink 收到的数据由另一个线程写进 `file`。返回 run 的结果和写盘结果；
/// 写盘出错后 sink 返回 false 叫停解压。
fn write_behind<R>(file: fs::File, run: impl FnOnce(&mut dyn FnMut(&[u8]) -> bool) -> R) -> (R, std::io::Result<()>) {
    const BUF: usize = 4 << 20;
    let failed = AtomicBool::new(false);
    std::thread::scope(|s| {
        let (full_tx, full_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
        let (free_tx, free_rx) = std::sync::mpsc::channel::<Vec<u8>>();
        free_tx.send(Vec::with_capacity(BUF)).unwrap();
        let failed = &failed;
        let writer = s.spawn(move || {
            use std::io::Write;
            let (mut file, mut res) = (file, Ok(()));
            for mut b in full_rx {
                if res.is_ok() {
                    res = file.write_all(&b);
                    failed.store(res.is_err(), Ordering::Relaxed);
                }
                b.clear();
                let _ = free_tx.send(b);
            }
            // bfs_reserve 可能先把文件撑到了登记的大小：按实际写到的位置定长
            if res.is_ok() {
                use std::io::Seek;
                res = file.stream_position().and_then(|n| file.set_len(n));
            }
            res
        });
        let mut buf = Vec::with_capacity(BUF);
        let result = run(&mut |mut data: &[u8]| {
            while !data.is_empty() && !failed.load(Ordering::Relaxed) {
                let n = (BUF - buf.len()).min(data.len());
                buf.extend_from_slice(&data[..n]);
                data = &data[n..];
                if buf.len() == BUF {
                    let empty = free_rx.recv().unwrap(); // 等写盘线程写完上一块
                    full_tx.send(std::mem::replace(&mut buf, empty)).unwrap();
                }
            }
            !failed.load(Ordering::Relaxed)
        });
        if !buf.is_empty() {
            full_tx.send(buf).unwrap();
        }
        drop(full_tx);
        (result, writer.join().unwrap())
    })
}

extern "C" {
    /// UnRAR 回看超过 1 GB 时从这个文件读（vendor/unrar-ng-sys/vendor/unrar/unpack.cpp 的 FarCopy）
    fn bdps5_set_far_fd(fd: std::ffi::c_int);
}

fn unpack_rar(
    archive: Result<unrar_ng::OpenArchive<unrar_ng::Process, unrar_ng::CursorBeforeHeader>, Error>,
    dest_real: &Path,
    p: &Progress,
    rar_err: &dyn Fn(unrar_ng::error::UnrarError) -> Error,
) -> Result<(), Error> {
    let mut archive = archive?;
    // 小文件解到内存时也得给 UnRAR 一个回看用的 fd：不给它就不限窗口，按字典大小申请（可达 4 GB）。
    // 小文件回看不会超过 1 GB，这个 fd 实际不会被读，随便一个能打开的就行。
    let dummy = fs::File::open(dest_real)?;
    with_writers(|files| {
    while let Some(header) = archive.read_header().map_err(rar_err)? {
        p.check_cancel()?;
        let (name, size, is_dir) = {
            let e = header.entry();
            (e.filename.to_string_lossy().into_owned(), e.unpacked_size, e.is_directory())
        };
        let out = safe_join(&dest_real, &name)?;
        if is_dir {
            fs::create_dir_all(&out)?;
            archive = header.skip().map_err(rar_err)?;
            continue;
        }
        files.prepare(dest_real, &out)?;
        if size <= SMALL_FILE {
            let mut data = Vec::with_capacity(size as usize);
            unsafe { bdps5_set_far_fd(std::os::fd::AsRawFd::as_raw_fd(&dummy)) };
            let next = header.process_to(
                |d| {
                    data.extend_from_slice(d);
                    data.len() as u64 <= size // 比登记的大就叫停，免得撑爆内存
                },
                &p.cancel,
            );
            unsafe { bdps5_set_far_fd(-1) };
            p.check_cancel()?;
            if data.len() as u64 > size {
                return Err(size_mismatch(&out));
            }
            archive = next.map_err(rar_err)?;
            files.send(out, data, p)?;
            continue;
        }
        *p.current.lock().unwrap() = Some(out.clone());
        // UnRAR 只解压。数据攒满 4 MB 交给写盘线程（PS5 上每次 write 很贵，ps5upload #826 实测小块写
        // 只有 ~10 MB/s）；两块缓冲轮换，一块在写盘时 UnRAR 接着解到另一块，解压和写盘同时进行。
        let file = fs::File::create(&out)?;
        crate::common::bfs_reserve(&file, &out, size);
        // PS5 只让 payload 常驻 ~1.5 GB，4 GB 的字典窗口会被换出、越过 4 GB 后慢到 ~30 MB/s。
        // 非固实包 UnRAR 把窗口限到 1 GB，更远的回看从已经写出的文件里读（落后 ≤ 12 MB，远小于 1 GB）。
        let reader = fs::File::open(&out)?;
        unsafe { bdps5_set_far_fd(std::os::fd::AsRawFd::as_raw_fd(&reader)) };
        let (next, written) = write_behind(file, |sink| {
            header.process_to(
                |data| {
                    // 进度在整个文件写完后才加（显示时读文件当前大小），这里每块都记一次活动：
                    // 解一个几十 GB 的文件要好几分钟，不记的话中途会被当成没有任务，防待机休眠失效
                    p.tick();
                    sink(data)
                },
                &p.cancel,
            )
        });
        unsafe { bdps5_set_far_fd(-1) };
        *p.current.lock().unwrap() = None;
        p.check_cancel()?; // 取消时 UnRAR 中途停下并报错，按取消处理
        written?; // 写盘出错（如磁盘满）时 UnRAR 也被叫停了，报写盘的错
        archive = next.map_err(rar_err)?;
        p.add(size);
    }
    Ok(())
    })
}

// ---------------- 验证完整性（不解压） ----------------

/// 验证压缩包有没有下坏，返回 JSON：`{"ok": 全部完好, "summary": 一句话, "items": [{"name","status":"ok|bad|unchecked","note"}]}`。
/// rar：每个分卷记着「本卷数据」的 CRC，逐卷核对，能指出坏的是哪一卷（最后一卷记的是解压后整个文件的
/// CRC，单读这一卷验不了）；zip：每个文件读一遍，按记录的 CRC 核对。`add` 返回错误就停（取消）。
pub fn verify(path: &Path, total: &dyn Fn(u64), add: &dyn Fn(u64) -> io::Result<()>) -> io::Result<String> {
    match detect(path) {
        Some(Kind::Rar) => verify_rar(path, total, add),
        Some(Kind::Zip) => verify_zip(path, total, add),
        Some(Kind::SevenZ) => Err(io::Error::other("7z 暂不支持验证")),
        None => Err(io::Error::other("不是 rar / zip 压缩包")),
    }
}

/// 这套 rar 的全部分卷（缺的也列出来，存在与否由调用方看）
fn rar_volume_list(path: &Path) -> Vec<PathBuf> {
    let dir = path.parent().unwrap_or(Path::new("."));
    if let Some((stem, width, have)) = rar_parts(path) {
        let max = have.last().copied().unwrap_or(1);
        return (1..=max).map(|k| dir.join(format!("{stem}.part{k:0width$}.rar"))).collect();
    }
    // 老式分卷：x.rar, x.r00, x.r01 …
    let mut v = vec![path.to_path_buf()];
    for k in 0.. {
        let next = path.with_extension(format!("r{k:02}"));
        if !next.exists() {
            break;
        }
        v.push(next);
    }
    v
}

/// rar 里一个文件头（只留验证要用的）
struct RarEntry {
    data_size: u64,
    crc: Option<u32>,
    split_before: bool,
    split_after: bool,
    /// 不压缩的存储方式：数据就是原文件，整文件的 CRC 也能直接对
    stored: bool,
    encrypted: bool,
}

enum Vol {
    Ok,
    Bad(String),
    /// 读了但验不了（原因）
    Unchecked(String),
}

fn verify_rar(path: &Path, total: &dyn Fn(u64), add: &dyn Fn(u64) -> io::Result<()>) -> io::Result<String> {
    let vols = rar_volume_list(path);
    total(vols.iter().filter_map(|v| v.metadata().ok()).map(|m| m.len()).sum());
    let mut items = Vec::new();
    let (mut bad, mut unchecked) = (0, 0);
    for v in &vols {
        let name = v.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let r = if v.exists() { check_rar_volume(v, add)? } else { Vol::Bad("缺少这个分卷".into()) };
        let (status, note) = match r {
            Vol::Ok => ("ok", String::new()),
            Vol::Bad(why) => {
                bad += 1;
                ("bad", why)
            }
            Vol::Unchecked(why) => {
                unchecked += 1;
                ("unchecked", why)
            }
        };
        items.push(serde_json::json!({ "name": name, "status": status, "note": note }));
    }
    let summary = if bad > 0 {
        format!("有 {bad} 个分卷损坏或缺失，重新下载标红的分卷")
    } else if unchecked > 0 {
        "没发现损坏（灰色的单独验不了，解压时才会验出来）".to_string()
    } else {
        format!("{} 个分卷全部完好", vols.len())
    };
    Ok(serde_json::json!({ "ok": bad == 0, "summary": summary, "items": items }).to_string())
}

fn check_rar_volume(v: &Path, add: &dyn Fn(u64) -> io::Result<()>) -> io::Result<Vol> {
    let mut f = io::BufReader::with_capacity(1 << 20, File::open(v)?);
    let mut sig = [0u8; 8];
    f.read_exact(&mut sig)?;
    let rar5 = &sig == b"Rar!\x1a\x07\x01\x00";
    if !rar5 && &sig[..7] != b"Rar!\x1a\x07\x00" {
        return Ok(Vol::Bad("文件头不对，不是 rar 分卷".into()));
    }
    if !rar5 {
        f.seek(SeekFrom::Start(7))?;
    }
    let mut checked = false;
    let mut why_not = String::new();
    loop {
        let entry = match if rar5 { rar5_next(&mut f) } else { rar4_next(&mut f) } {
            Ok(Some(e)) => e,
            Ok(None) => break,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(Vol::Bad("文件被截断了".into())),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => return Ok(Vol::Bad(e.to_string())),
            Err(e) => return Err(e),
        };
        let Some(entry) = entry else { continue }; // 不是文件头，已跳过
        let verifiable = entry.crc.is_some() && !entry.encrypted && (entry.split_after || (entry.stored && !entry.split_before));
        if !verifiable {
            why_not = if entry.encrypted {
                "加了密，验不了".into()
            } else if entry.split_before {
                "最后一卷，解压时才能验".into()
            } else {
                "单卷压缩包，解压时才能验".into()
            };
            skip_counted(&mut f, entry.data_size, add)?;
            continue;
        }
        let got = crc_of(&mut f, entry.data_size, add)?;
        if Some(got) != entry.crc {
            return Ok(Vol::Bad("数据校验不符，下载时坏了".into()));
        }
        checked = true;
    }
    Ok(if checked || why_not.is_empty() { Vol::Ok } else { Vol::Unchecked(why_not) })
}

/// 读 n 个字节算 CRC32
fn crc_of(f: &mut impl Read, mut n: u64, add: &dyn Fn(u64) -> io::Result<()>) -> io::Result<u32> {
    let mut crc = crc32fast::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    while n > 0 {
        let k = f.read(&mut buf[..n.min(1 << 20) as usize])?;
        if k == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        crc.update(&buf[..k]);
        add(k as u64)?;
        n -= k as u64;
    }
    Ok(crc.finalize())
}

fn skip_counted(f: &mut io::BufReader<File>, n: u64, add: &dyn Fn(u64) -> io::Result<()>) -> io::Result<()> {
    f.seek_relative(n as i64)?;
    add(n)
}

fn vint(b: &[u8], i: &mut usize) -> io::Result<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let c = *b.get(*i).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "文件头损坏"))?;
        *i += 1;
        v |= u64::from(c & 0x7f) << shift;
        if c & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, "文件头损坏"))
}

/// 读下一个 RAR5 头。Ok(None) = 卷结束；Ok(Some(None)) = 非文件头（数据已跳过）
fn rar5_next(f: &mut io::BufReader<File>) -> io::Result<Option<Option<RarEntry>>> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "文件头损坏");
    let mut crc = [0u8; 4];
    match f.read_exact(&mut crc) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None), // 没有结束头也算读完
        r => r?,
    }
    // 头大小是 vint，最多 3 字节（头不超过 2 MB）
    let mut size_bytes = Vec::with_capacity(3);
    loop {
        let mut c = [0u8; 1];
        f.read_exact(&mut c)?;
        size_bytes.push(c[0]);
        if c[0] & 0x80 == 0 {
            break;
        }
        if size_bytes.len() >= 3 {
            return Err(bad());
        }
    }
    let hsize = vint(&size_bytes, &mut 0)? as usize;
    let mut h = vec![0u8; hsize];
    f.read_exact(&mut h)?;
    let mut hc = crc32fast::Hasher::new();
    hc.update(&size_bytes);
    hc.update(&h);
    if hc.finalize() != u32::from_le_bytes(crc) {
        return Err(bad());
    }
    let i = &mut 0;
    let htype = vint(&h, i)?;
    let hflags = vint(&h, i)?;
    let extra_size = if hflags & 1 != 0 { vint(&h, i)? as usize } else { 0 };
    let data_size = if hflags & 2 != 0 { vint(&h, i)? } else { 0 };
    match htype {
        4 => return Err(io::Error::other("文件名也加了密，验不了")),
        5 => return Ok(None),
        2 => {}
        _ => {
            f.seek_relative(data_size as i64)?;
            return Ok(Some(None));
        }
    }
    let fflags = vint(&h, i)?;
    vint(&h, i)?; // 解压后大小
    vint(&h, i)?; // 属性
    if fflags & 2 != 0 {
        *i += 4; // mtime
    }
    let crc = if fflags & 4 != 0 {
        let b = h.get(*i..*i + 4).ok_or_else(bad)?;
        *i += 4;
        Some(u32::from_le_bytes(b.try_into().unwrap()))
    } else {
        None
    };
    let method = (vint(&h, i)? >> 7) & 7;
    // 附加区在头的最后，类型 1 = 加密
    let mut encrypted = false;
    let mut e = hsize.checked_sub(extra_size).ok_or_else(bad)?;
    while e < hsize {
        let rsize = vint(&h, &mut e)? as usize;
        let start = e;
        if vint(&h, &mut e)? == 1 {
            encrypted = true;
        }
        e = start + rsize;
    }
    Ok(Some(Some(RarEntry {
        data_size,
        crc,
        split_before: hflags & 8 != 0,
        split_after: hflags & 0x10 != 0,
        stored: method == 0,
        encrypted,
    })))
}

/// 读下一个 RAR4（RAR 2.9–4.x）块，返回值同 rar5_next
fn rar4_next(f: &mut io::BufReader<File>) -> io::Result<Option<Option<RarEntry>>> {
    let mut b = [0u8; 7];
    match f.read_exact(&mut b) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        r => r?,
    }
    let htype = b[2];
    let flags = u16::from_le_bytes([b[3], b[4]]);
    let size = u16::from_le_bytes([b[5], b[6]]) as usize;
    let mut h = vec![0u8; size.checked_sub(7).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "文件头损坏"))?];
    f.read_exact(&mut h)?;
    let u32_at = |o: usize| h.get(o..o + 4).map(|x| u32::from_le_bytes(x.try_into().unwrap()));
    match htype {
        0x73 if flags & 0x80 != 0 => return Err(io::Error::other("文件名也加了密，验不了")),
        0x7b => return Ok(None),
        0x74 => {}
        _ => {
            let add = if flags & 0x8000 != 0 { u32_at(0).unwrap_or(0) } else { 0 };
            f.seek_relative(add as i64)?;
            return Ok(Some(None));
        }
    }
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "文件头损坏");
    let mut data_size = u64::from(u32_at(0).ok_or_else(bad)?);
    if flags & 0x100 != 0 {
        data_size |= u64::from(u32_at(25).ok_or_else(bad)?) << 32;
    }
    Ok(Some(Some(RarEntry {
        data_size,
        crc: u32_at(9),
        split_before: flags & 1 != 0,
        split_after: flags & 2 != 0,
        stored: h.get(18) == Some(&0x30),
        encrypted: flags & 4 != 0,
    })))
}

fn verify_zip(path: &Path, total: &dyn Fn(u64), add: &dyn Fn(u64) -> io::Result<()>) -> io::Result<String> {
    let mut z = zip::ZipArchive::new(SeekBuf::new(File::open(path)?)).map_err(io::Error::other)?;
    let mut sum = 0;
    for i in 0..z.len() {
        sum += z.by_index_raw(i).map_err(io::Error::other)?.size();
    }
    total(sum);
    let (mut bad, mut skipped) = (Vec::new(), 0);
    let mut buf = vec![0u8; 1 << 20];
    for i in 0..z.len() {
        let mut e = match z.by_index(i) {
            Ok(e) => e,
            Err(zip::result::ZipError::UnsupportedArchive(_)) => {
                skipped += 1; // 加密 / 不支持的压缩方式
                continue;
            }
            Err(e) => return Err(io::Error::other(e)),
        };
        let name = zip_name(e.name_raw());
        loop {
            match e.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => add(n as u64)?,
                Err(_) => {
                    bad.push(name);
                    break;
                }
            }
        }
    }
    let mut summary = if bad.is_empty() { format!("{} 个文件全部完好", z.len() - skipped) } else { format!("有 {} 个文件损坏，重新下载这个压缩包", bad.len()) };
    if skipped > 0 {
        summary += &format!("（{skipped} 个加了密或格式不支持，没验）");
    }
    let items: Vec<_> = bad.iter().map(|n| serde_json::json!({ "name": n, "status": "bad", "note": "校验不符" })).collect();
    Ok(serde_json::json!({ "ok": bad.is_empty(), "summary": summary, "items": items }).to_string())
}

#[cfg(test)]
mod tests {

    /// 手工拼一个 RAR5 分卷：一个文件头（data + 是否续到下一卷）加结束头
    fn rar5_volume(data: &[u8], crc: u32, split_before: bool, split_after: bool) -> Vec<u8> {
        fn v(mut x: u64, out: &mut Vec<u8>) {
            loop {
                let b = (x & 0x7f) as u8;
                x >>= 7;
                if x == 0 {
                    out.push(b);
                    break;
                }
                out.push(b | 0x80);
            }
        }
        fn block(body: Vec<u8>, out: &mut Vec<u8>) {
            let mut size = Vec::new();
            v(body.len() as u64, &mut size);
            let mut c = crc32fast::Hasher::new();
            c.update(&size);
            c.update(&body);
            out.extend(c.finalize().to_le_bytes());
            out.extend(size);
            out.extend(body);
        }
        let mut out = b"Rar!\x1a\x07\x01\x00".to_vec();
        let mut h = Vec::new();
        v(2, &mut h); // 文件头
        v(2 | if split_before { 8 } else { 0 } | if split_after { 0x10 } else { 0 }, &mut h);
        v(data.len() as u64, &mut h);
        v(4, &mut h); // 有 CRC
        v(data.len() as u64, &mut h);
        v(0, &mut h);
        h.extend(crc.to_le_bytes());
        v(0, &mut h); // 存储方式
        v(0, &mut h);
        v(1, &mut h);
        h.push(b'a');
        block(h, &mut out);
        out.extend(data);
        let mut end = Vec::new();
        v(5, &mut end);
        v(0, &mut end);
        v(0, &mut end);
        block(end, &mut out);
        out
    }

    #[test]
    fn verify_rar_points_at_bad_volume() {
        let t = tempfile::TempDir::new().unwrap();
        let crc = |d: &[u8]| crc32fast::hash(d);
        let (a, b) = (vec![1u8; 5000], vec![2u8; 3000]);
        fs::write(t.path().join("G.part1.rar"), rar5_volume(&a, crc(&a), false, true)).unwrap();
        let mut bad = rar5_volume(&b, crc(&b), true, true);
        let n = bad.len();
        bad[n - 100] ^= 0xff; // part2 的数据坏了一个字节
        fs::write(t.path().join("G.part2.rar"), bad).unwrap();
        fs::write(t.path().join("G.part4.rar"), rar5_volume(b"z", 0, true, false)).unwrap();
        let out: serde_json::Value = serde_json::from_str(&verify(&t.path().join("G.part1.rar"), &|_| {}, &|_| Ok(())).unwrap()).unwrap();
        let st: Vec<_> = out["items"].as_array().unwrap().iter().map(|i| (i["name"].as_str().unwrap(), i["status"].as_str().unwrap())).collect();
        assert_eq!(st, [("G.part1.rar", "ok"), ("G.part2.rar", "bad"), ("G.part3.rar", "bad"), ("G.part4.rar", "unchecked")]);
        assert_eq!(out["items"][1]["note"], "数据校验不符，下载时坏了");
        assert_eq!(out["ok"], false);
        assert!(out["summary"].as_str().unwrap().starts_with("有 2 个分卷"));
    }

    #[test]
    fn unrar_fatal_errors_return_instead_of_throwing() {
        extern "C" {
            fn bdps5_jump_test() -> std::ffi::c_int; // dll.cpp: ErrHandler.Exit(RARX_CRC) under a Bdps5Jump
        }
        assert_eq!(unsafe { bdps5_jump_test() }, 3);
    }

    #[test]
    fn write_behind_keeps_order() {
        let dir = std::env::temp_dir().join(format!("wb-test-{}", std::process::id()));
        let data: Vec<u8> = (0..10_500_000u32).map(|i| (i * 7 + i / 4093) as u8).collect();
        let (n, res) = write_behind(fs::File::create(&dir).unwrap(), |sink| {
            data.chunks(77_777).map(|c| sink(c)).filter(|ok| *ok).count()
        });
        res.unwrap();
        assert_eq!(n, data.len().div_ceil(77_777));
        assert!(fs::read(&dir).unwrap() == data);
        fs::remove_file(&dir).unwrap();
    }

    #[test]
    fn reports_missing_rar_volumes() {
        let dir = std::env::temp_dir().join(format!("rarvol-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for k in [1, 2, 4, 6] {
            fs::write(dir.join(format!("A B.part{k:02}.rar")), b"").unwrap();
        }
        let got = missing_rar_volumes(&dir.join("A B.part01.rar"));
        assert_eq!(got, vec!["A B.part03.rar", "A B.part05.rar"]);
        assert!(missing_rar_volumes(&dir.join("x.rar")).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    use super::*;

    #[test]
    fn seekbuf_matches_file() {
        let path = std::env::temp_dir().join(format!("seekbuf-{}", std::process::id()));
        let data: Vec<u8> = (0..10_000_000u32).map(|i| (i * 7 % 256) as u8).collect();
        fs::write(&path, &data).unwrap();
        let mut r = SeekBuf::new(File::open(&path).unwrap());
        let mut buf = [0u8; 1000];
        for &(from, at) in &[(SeekFrom::Start(5), 5u64), (SeekFrom::Start(4_200_000), 4_200_000), (SeekFrom::Current(-300_000), 3_901_000), (SeekFrom::Start(100), 100), (SeekFrom::End(-1000), 9_999_000)] {
            assert_eq!(r.seek(from).unwrap(), at);
            r.read_exact(&mut buf).unwrap();
            assert_eq!(&buf[..], &data[at as usize..at as usize + 1000]);
        }
        fs::remove_file(&path).unwrap();
    }

    /// 小文件走并行写盘线程、大文件当场写，内容和目录都要对
    #[test]
    fn extracts_zip_small_and_big_files() {
        use std::io::Write as _;
        let dir = std::env::temp_dir().join(format!("zipx-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("t.zip");
        let mut w = zip::ZipWriter::new(File::create(&src).unwrap());
        let opt = zip::write::SimpleFileOptions::default();
        for i in 0..300 {
            w.start_file(format!("d{}/f{i}.txt", i % 7), opt).unwrap();
            w.write_all(format!("file {i}").as_bytes()).unwrap();
        }
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        w.start_file("big.bin", opt).unwrap();
        w.write_all(&big).unwrap();
        w.finish().unwrap();
        let p = Progress::default();
        let dest = extract(&src, None, None, &p).unwrap();
        for i in 0..300 {
            assert_eq!(fs::read_to_string(dest.join(format!("d{}/f{i}.txt", i % 7))).unwrap(), format!("file {i}"));
        }
        assert_eq!(fs::read(dest.join("big.bin")).unwrap(), big);
        assert_eq!(p.bytes(), p.total.load(Ordering::Relaxed));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// 用 RAR_SAMPLE 指向的压缩包（unrar.rs 的 data/version.rar）实测解压；没设就跳过。
    #[test]
    fn extracts_real_rar() {
        let Ok(sample) = std::env::var("RAR_SAMPLE") else { return };
        let dir = std::env::temp_dir().join(format!("rarx-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("version.rar");
        fs::copy(&sample, &src).unwrap();
        let p = Progress::default();
        let dest = extract(&src, None, None, &p).unwrap();
        let got = fs::read_to_string(dest.join("VERSION")).unwrap();
        assert_eq!(got.trim(), "unrar-0.4.0");
        assert_eq!(p.bytes(), got.len() as u64);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn paths_and_names() {
        let d = Path::new("/x");
        assert_eq!(safe_join(d, "a/b.txt").unwrap(), Path::new("/x/a/b.txt"));
        assert_eq!(safe_join(d, "a\\b.txt").unwrap(), Path::new("/x/a/b.txt"));
        assert!(safe_join(d, "../b").is_err());
        assert!(safe_join(d, "/etc/passwd").is_err());
        assert!(safe_join(d, "a/../../b").is_err());
        assert!(safe_join(d, "").is_err());
        assert!(is_later_rar_volume(Path::new("/d/Game.part2.rar")));
        assert!(!is_later_rar_volume(Path::new("/d/Game.part01.rar")));
        assert!(!is_later_rar_volume(Path::new("/d/Game.rar")));
        let t = std::env::temp_dir().join(format!("bd-archive-test-{}", std::process::id()));
        fs::create_dir_all(&t).unwrap();
        assert_eq!(unique_dest(&t.join("Game.part1.rar")), t.join("Game"));
        assert_eq!(unique_dest(&t.join("Pack.7z.001")), t.join("Pack"));
        assert_eq!(unique_dest(&t.join("a.ZIP")), t.join("a"));
        fs::create_dir(t.join("a")).unwrap();
        assert_eq!(unique_dest(&t.join("a.zip")), t.join("a (2)"));
        fs::write(t.join("b"), "").unwrap(); // 同名文件也要避开
        assert_eq!(unique_in(&t, "b"), t.join("b (2)"));
        assert_eq!(unique_in(&t, " "), t.join("解压"));
        fs::remove_dir_all(&t).unwrap();
        assert_eq!(zip_name(&[0xD6, 0xD0, 0xCE, 0xC4]), "中文");
    }
}
