//! 一键解压（`archive` 特性，PS5 版开启）：zip / 7z / rar，支持密码和分卷。
//!
//! 解压到压缩包旁边新建的同名文件夹（已存在则加编号），从不覆盖已有文件；
//! 失败或取消时只删除这次新建的文件夹。每个条目的路径都会检查，写不到目标
//! 文件夹以外（`..`、绝对路径、经由符号链接的目录都会被拒绝）。

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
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
    #[error("空间不足：解压后约 {need} 字节，剩余 {free} 字节")]
    NoSpace { need: u64, free: u64 },
    #[error("压缩包里有不安全的路径，已停止：{0}")]
    UnsafePath(String),
    #[error("已取消")]
    Cancelled,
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
            Error::NoSpace { .. } => "no_space",
            Error::UnsafePath(_) => "unsafe_path",
            Error::Cancelled => "cancelled",
            Error::Unsupported => "unsupported",
            Error::Other(_) => "failed",
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Other(e.to_string())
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
        // 解压期间同样阻止自动待机（见 downloader::scheduler::TRANSFER_ROUNDS）
        crate::downloader::scheduler::TRANSFER_ROUNDS.fetch_add(1, Ordering::Relaxed);
    }

    fn check_cancel(&self) -> Result<(), Error> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// 解压 `archive`，返回新建的目标文件夹。
pub fn extract(archive: &Path, password: Option<&str>, p: &Progress) -> Result<PathBuf, Error> {
    let kind = detect(archive).ok_or(Error::Unsupported)?;
    if kind == Kind::Rar && is_later_rar_volume(archive) {
        return Err(Error::NotFirstVolume);
    }
    let dest = unique_dest(archive);
    fs::create_dir(&dest)?;
    let result = match kind {
        Kind::Zip => extract_zip(archive, &dest, password, p),
        Kind::SevenZ => extract_7z(archive, &dest, password, p),
        Kind::Rar => extract_rar(archive, &dest, password, p),
    };
    match result {
        Ok(()) => Ok(dest),
        Err(e) => {
            let _ = fs::remove_dir_all(&dest);
            Err(e)
        }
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

/// 压缩包旁边的同名文件夹：去掉 .zip / .7z(.001) / (.part1).rar，已存在则加 " (2)"…
fn unique_dest(archive: &Path) -> PathBuf {
    let parent = archive.parent().unwrap_or(Path::new("."));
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
    let stem = match name[..stem_len].trim() {
        "" => "解压",
        s => s,
    };
    let mut dest = parent.join(stem);
    let mut i = 2;
    while dest.exists() {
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

fn write_file(r: &mut dyn Read, out: &Path, p: &Progress) -> Result<(), Error> {
    let mut f = File::create(out)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        p.check_cancel()?;
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        f.write_all(&buf[..n])?;
        p.add(n as u64);
    }
}

// ---------------- zip ----------------

fn extract_zip(path: &Path, dest: &Path, password: Option<&str>, p: &Progress) -> Result<(), Error> {
    let zip_err = |e: zip::result::ZipError| match e {
        zip::result::ZipError::UnsupportedArchive(m) if m == zip::result::ZipError::PASSWORD_REQUIRED => {
            Error::PasswordRequired
        }
        e => Error::Other(format!("zip: {e}")),
    };
    let mut z = zip::ZipArchive::new(File::open(path)?).map_err(zip_err)?;
    let mut total = 0;
    for i in 0..z.len() {
        total += z.by_index_raw(i).map_err(zip_err)?.size();
    }
    p.total.store(total, Ordering::Relaxed);
    check_space(dest, total)?;
    let dest_real = dest.canonicalize()?;
    for i in 0..z.len() {
        p.check_cancel()?;
        let mut f = match password {
            Some(pw) => z.by_index_decrypt(i, pw.as_bytes()).map_err(zip_err)?.map_err(|_| Error::WrongPassword)?,
            None => z.by_index(i).map_err(zip_err)?,
        };
        let out = safe_join(&dest_real, &zip_name(f.name_raw()))?;
        if f.is_dir() {
            fs::create_dir_all(&out)?;
            continue;
        }
        prepare_parent(&dest_real, &out)?;
        write_file(&mut f, &out, p)?;
    }
    Ok(())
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
        e => Error::Other(format!("7z: {e}")),
    };
    let pw = password.map(sevenz_rust2::Password::new).unwrap_or_else(sevenz_rust2::Password::empty);
    let mut reader = sevenz_rust2::ArchiveReader::new(Volumes::open(path)?, pw).map_err(sz_err)?;
    let total = reader.archive().files.iter().filter(|e| !e.is_directory()).map(|e| e.size()).sum();
    p.total.store(total, Ordering::Relaxed);
    check_space(dest, total)?;
    let dest_real = dest.canonicalize()?;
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
                prepare_parent(&dest_real, &out)?;
                write_file(data, &out, p)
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
        _ => Error::Other(format!("rar: {e}")),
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
    let mut archive = open().open_for_processing().map_err(rar_err)?;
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
        prepare_parent(&dest_real, &out)?;
        *p.current.lock().unwrap() = Some(out.clone());
        let next = header.extract_to(&out);
        *p.current.lock().unwrap() = None;
        archive = next.map_err(rar_err)?;
        p.add(size);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        fs::remove_dir_all(&t).unwrap();
        assert_eq!(zip_name(&[0xD6, 0xD0, 0xCE, 0xC4]), "中文");
    }
}
