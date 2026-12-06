//! 本地文件页的文件管理操作：新建文件夹、属性与权限、复制 / 移动（粘贴）、压缩成 zip、MD5 / CRC32。
//! 路径规则同 local_files（`?all=true` 为全盘模式）。耗时的粘贴和校验是后台任务，可查进度、可取消。

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path as UrlPath, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::server::handlers::local_files::{in_use, plain_name, resolve, writable, Scope, IN_USE, READ_ONLY};
use crate::server::handlers::ApiResponse;
use crate::server::AppState;

fn err<T: Serialize>(code: i32, msg: impl Into<String>) -> Json<ApiResponse<T>> {
    Json(ApiResponse::error(code, msg.into()))
}

// ---------------- 新建文件夹 ----------------

#[derive(Deserialize)]
pub struct MkdirRequest {
    dir: String,
    name: String,
}

pub async fn mkdir(State(state): State<AppState>, Query(scope): Query<Scope>, Json(req): Json<MkdirRequest>) -> Json<ApiResponse<String>> {
    let Some(dir) = resolve(&state, &req.dir, scope.all).await.filter(|p| p.is_dir()) else {
        return err(400, "目标文件夹不存在或不在下载目录内");
    };
    if !writable(&dir, false, scope.all) {
        return err(403, READ_ONLY);
    }
    let name = req.name.trim();
    if !plain_name(name) {
        return err(400, format!("名称不合法: {name}"));
    }
    let target = dir.join(name);
    if target.symlink_metadata().is_ok() {
        return err(409, format!("已存在同名文件: {name}"));
    }
    match fs::create_dir(&target) {
        Ok(()) => Json(ApiResponse::success(target.display().to_string())),
        Err(e) => err(500, format!("新建文件夹失败: {e}")),
    }
}

// ---------------- 属性与权限 ----------------

#[derive(Deserialize)]
pub struct PathQuery {
    path: String,
}

#[derive(Serialize)]
pub struct StatInfo {
    path: String,
    name: String,
    /// file / directory / symlink / other
    kind: &'static str,
    link_target: Option<String>,
    size: u64,
    /// 权限位（八进制里的 0o777 部分）
    mode: u32,
    uid: u32,
    gid: u32,
    modified: i64,
    accessed: i64,
    changed: i64,
    /// 文件夹：里面的文件数 / 子文件夹数 / 总大小（size）；统计超过 3 秒就停，partial = true
    files: u64,
    dirs: u64,
    partial: bool,
}

pub async fn stat(State(state): State<AppState>, Query(scope): Query<Scope>, Query(q): Query<PathQuery>) -> Json<ApiResponse<StatInfo>> {
    let Some(path) = resolve(&state, &q.path, scope.all).await else {
        return err(404, "文件不存在或不在下载目录内");
    };
    let result = tokio::task::spawn_blocking(move || -> io::Result<StatInfo> {
        let lm = path.symlink_metadata()?;
        let is_link = lm.file_type().is_symlink();
        // 链接显示它指向的东西的大小 / 类型，权限和时间用链接本身的
        let m = if is_link { path.metadata().unwrap_or_else(|_| lm.clone()) } else { lm.clone() };
        let kind = if is_link { "symlink" } else if m.is_dir() { "directory" } else if m.is_file() { "file" } else { "other" };
        let (mut size, mut files, mut dirs, mut partial) = (m.len(), 0, 0, false);
        if m.is_dir() {
            size = 0;
            let deadline = Instant::now() + Duration::from_secs(3);
            for entry in walkdir::WalkDir::new(&path).min_depth(1).into_iter().flatten() {
                if Instant::now() > deadline {
                    partial = true;
                    break;
                }
                let ft = entry.file_type();
                if ft.is_dir() {
                    dirs += 1;
                } else {
                    files += 1;
                    size += entry.metadata().map(|m| m.len()).unwrap_or(0);
                }
            }
        }
        Ok(StatInfo {
            path: path.display().to_string(),
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()),
            kind,
            link_target: is_link.then(|| fs::read_link(&path).map(|t| t.display().to_string()).unwrap_or_default()),
            size,
            mode: lm.mode() & 0o7777,
            uid: lm.uid(),
            gid: lm.gid(),
            modified: lm.mtime(),
            accessed: lm.atime(),
            changed: lm.ctime(),
            files,
            dirs,
            partial,
        })
    })
    .await;
    match result {
        Ok(Ok(info)) => Json(ApiResponse::success(info)),
        Ok(Err(e)) => err(500, format!("读取属性失败: {e}")),
        Err(e) => err(500, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct ChmodRequest {
    path: String,
    /// 八进制字符串，如 "755"
    mode: String,
    #[serde(default)]
    recursive: bool,
}

pub async fn chmod(State(state): State<AppState>, Query(scope): Query<Scope>, Json(req): Json<ChmodRequest>) -> Json<ApiResponse<String>> {
    let Some(path) = resolve(&state, &req.path, scope.all).await else {
        return err(404, "文件不存在或不在下载目录内");
    };
    if !writable(&path, true, scope.all) {
        return err(403, READ_ONLY);
    }
    let Ok(mode) = u32::from_str_radix(req.mode.trim(), 8).map(|m| m & 0o7777) else {
        return err(400, format!("权限格式不对: {}", req.mode));
    };
    let recursive = req.recursive;
    let result = tokio::task::spawn_blocking(move || -> io::Result<u64> {
        let set = |p: &Path| fs::set_permissions(p, fs::Permissions::from_mode(mode));
        if !recursive || !path.is_dir() {
            set(&path)?;
            return Ok(1);
        }
        let mut n = 0;
        for entry in walkdir::WalkDir::new(&path) {
            let entry = entry?;
            if !entry.path_is_symlink() {
                set(entry.path())?;
                n += 1;
            }
        }
        Ok(n)
    })
    .await;
    match result {
        Ok(Ok(n)) => Json(ApiResponse::success(format!("已修改 {n} 项"))),
        Ok(Err(e)) => err(500, format!("修改权限失败: {e}")),
        Err(e) => err(500, e.to_string()),
    }
}

// ---------------- 后台任务：粘贴（复制 / 移动）、校验 ----------------

struct Job {
    id: String,
    /// copy / move / zip / md5 / crc32
    kind: &'static str,
    title: String,
    /// running / done / failed / cancelled
    status: &'static str,
    result: Option<String>,
    error: Option<String>,
    progress: Arc<Progress>,
}

#[derive(Default)]
struct Progress {
    done: AtomicU64,
    total: AtomicU64,
    cancel: AtomicBool,
}

impl Progress {
    fn add(&self, n: u64) -> io::Result<()> {
        self.done.fetch_add(n, Ordering::Relaxed);
        crate::downloader::scheduler::TRANSFER_ROUNDS.fetch_add(1, Ordering::Relaxed); // 期间阻止自动待机
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "已取消"));
        }
        Ok(())
    }
}

// ponytail: 进程内任务列表，重启即清空，只留最近 20 个（同解压任务）
static JOBS: LazyLock<Mutex<Vec<Job>>> = LazyLock::new(Default::default);

#[derive(Serialize)]
pub struct JobView {
    id: String,
    kind: &'static str,
    title: String,
    status: &'static str,
    result: Option<String>,
    error: Option<String>,
    done_bytes: u64,
    total_bytes: u64,
}

fn spawn_job(kind: &'static str, title: String, work: impl FnOnce(&Progress) -> io::Result<String> + Send + 'static) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let progress = Arc::new(Progress::default());
    {
        let mut jobs = JOBS.lock().unwrap();
        jobs.insert(0, Job { id: id.clone(), kind, title, status: "running", result: None, error: None, progress: progress.clone() });
        jobs.truncate(20);
    }
    let job_id = id.clone();
    tokio::task::spawn_blocking(move || {
        let outcome = work(&progress);
        let mut jobs = JOBS.lock().unwrap();
        let Some(job) = jobs.iter_mut().find(|j| j.id == job_id) else { return };
        match outcome {
            Ok(r) => {
                job.status = "done";
                job.result = Some(r);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => job.status = "cancelled",
            Err(e) => {
                tracing::warn!("文件操作失败: {}: {}", job.title, e);
                job.status = "failed";
                job.error = Some(e.to_string());
            }
        }
    });
    id
}

pub async fn list_jobs() -> Json<ApiResponse<Vec<JobView>>> {
    let jobs = JOBS.lock().unwrap();
    let views = jobs
        .iter()
        .map(|j| JobView {
            id: j.id.clone(),
            kind: j.kind,
            title: j.title.clone(),
            status: j.status,
            result: j.result.clone(),
            error: j.error.clone(),
            done_bytes: j.progress.done.load(Ordering::Relaxed),
            total_bytes: j.progress.total.load(Ordering::Relaxed),
        })
        .collect();
    Json(ApiResponse::success(views))
}

pub async fn cancel_job(UrlPath(id): UrlPath<String>) -> Json<ApiResponse<String>> {
    let jobs = JOBS.lock().unwrap();
    match jobs.iter().find(|j| j.id == id && j.status == "running") {
        Some(j) => {
            j.progress.cancel.store(true, Ordering::Relaxed);
            Json(ApiResponse::success("cancelling".into()))
        }
        None => err(404, "没有这个进行中的任务"),
    }
}

// ---- 校验 ----

#[derive(Deserialize)]
pub struct HashRequest {
    path: String,
    /// md5 / crc32
    algo: String,
}

pub async fn hash(State(state): State<AppState>, Query(scope): Query<Scope>, Json(req): Json<HashRequest>) -> Json<ApiResponse<String>> {
    let Some(path) = resolve(&state, &req.path, scope.all).await.filter(|p| p.is_file()) else {
        return err(404, "文件不存在或不在下载目录内");
    };
    let kind = match req.algo.as_str() {
        "md5" => "md5",
        "crc32" => "crc32",
        other => return err(400, format!("不支持的校验算法: {other}")),
    };
    let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Json(ApiResponse::success(spawn_job(kind, title, move |p| hash_file(&path, kind, p))))
}

fn hash_file(path: &Path, kind: &str, p: &Progress) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    p.total.store(file.metadata()?.len(), Ordering::Relaxed);
    let mut md5 = md5::Context::new();
    let mut crc = crc32fast::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if kind == "md5" {
            md5.consume(&buf[..n]);
        } else {
            crc.update(&buf[..n]);
        }
        p.add(n as u64)?;
    }
    Ok(if kind == "md5" { format!("{:x}", md5.compute()) } else { format!("{:08X}", crc.finalize()) })
}

// ---- 粘贴 ----

#[derive(Deserialize)]
pub struct PasteRequest {
    sources: Vec<String>,
    dest_dir: String,
    /// copy / move
    mode: String,
}

pub async fn paste(State(state): State<AppState>, Query(scope): Query<Scope>, Json(req): Json<PasteRequest>) -> Json<ApiResponse<String>> {
    let Some(dest) = resolve(&state, &req.dest_dir, scope.all).await.filter(|p| p.is_dir()) else {
        return err(400, "目标文件夹不存在或不在下载目录内");
    };
    if !writable(&dest, false, scope.all) {
        return err(403, READ_ONLY);
    }
    let mode: &'static str = match req.mode.as_str() {
        "copy" => "copy",
        "move" => "move",
        other => return err(400, format!("未知操作: {other}")),
    };
    // 来源可能是在另一种模式下剪切的：全盘模式能访问的都能当来源，下载目录模式只认下载目录里的
    let mut sources = Vec::new();
    for s in &req.sources {
        let Some(src) = resolve(&state, s, scope.all).await.filter(|p| p.parent().is_some()) else {
            return err(400, format!("找不到: {s}"));
        };
        if mode == "move" && !writable(&src, true, scope.all) {
            return err(403, format!("{}：{READ_ONLY}", src.display()));
        }
        if mode == "move" && in_use(&src) {
            return err(409, format!("{}：{IN_USE}", src.display()));
        }
        if dest.starts_with(&src) {
            return err(400, format!("不能把文件夹放进它自己里面: {}", src.display()));
        }
        sources.push(src);
    }
    if sources.is_empty() {
        return err(400, "没有要粘贴的文件");
    }
    let title = match sources.as_slice() {
        [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        many => format!("{} 项", many.len()),
    };
    Json(ApiResponse::success(spawn_job(mode, title, move |p| paste_all(&sources, &dest, mode == "move", p))))
}

fn paste_all(sources: &[PathBuf], dest: &Path, moving: bool, p: &Progress) -> io::Result<String> {
    // 移动到原来所在的文件夹：什么都不用做
    let sources: Vec<&PathBuf> = sources.iter().filter(|s| !(moving && s.parent() == Some(dest))).collect();
    // 同一个分区里的移动直接改名，不计进度；剩下的要逐字节复制
    // 跨分区不能 rename：PS5 内核碰到跨挂载点的 rename 会 panic（不是报 EXDEV），先比设备号
    let dest_dev = dest.metadata()?.dev();
    let mut to_copy = Vec::new();
    for src in sources {
        let target = free_name(dest, src);
        if moving && src.symlink_metadata()?.dev() == dest_dev {
            fs::rename(src, &target)?;
            continue;
        }
        to_copy.push((src, target));
    }
    let total: u64 = to_copy.iter().map(|(s, _)| tree_size(s)).sum();
    p.total.store(total, Ordering::Relaxed);
    for (src, target) in &to_copy {
        if let Err(e) = copy_tree(src, target, p) {
            // 半截的目标删掉，来源原封不动
            let _ = remove_any(target);
            return Err(e);
        }
        if moving {
            remove_any(src)?;
        }
    }
    Ok(dest.display().to_string())
}

// ---- 压缩成 zip ----

#[derive(Deserialize)]
pub struct ZipRequest {
    /// 要压缩的文件或文件夹
    source: String,
    /// 生成的 zip 的完整路径
    dest: String,
    /// store（只打包）/ fast / normal / best
    level: String,
}

pub async fn compress(State(state): State<AppState>, Query(scope): Query<Scope>, Json(req): Json<ZipRequest>) -> Json<ApiResponse<String>> {
    let Some(src) = resolve(&state, &req.source, scope.all).await.filter(|p| p.parent().is_some()) else {
        return err(404, format!("找不到: {}", req.source));
    };
    let dest = PathBuf::from(&req.dest);
    let (Some(dir), Some(name)) = (dest.parent(), dest.file_name().filter(|n| plain_name(&n.to_string_lossy()))) else {
        return err(400, "保存路径不对");
    };
    let Some(dir) = resolve(&state, &dir.to_string_lossy(), scope.all).await.filter(|p| p.is_dir()) else {
        return err(400, "保存位置不存在或不在下载目录内");
    };
    if !writable(&dir, false, scope.all) {
        return err(403, READ_ONLY);
    }
    let dest = dir.join(name);
    if dest.symlink_metadata().is_ok() {
        return err(409, format!("已经有同名文件: {}", dest.display()));
    }
    if dest.starts_with(&src) {
        return err(400, "不能把压缩包存到要压缩的文件夹里面");
    }
    let level = match req.level.as_str() {
        "store" => None,
        "fast" => Some(1),
        "normal" => Some(6),
        "best" => Some(9),
        other => return err(400, format!("未知压缩级别: {other}")),
    };
    let title = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Json(ApiResponse::success(spawn_job("zip", title, move |p| {
        zip_tree(&src, &dest, level, p).inspect_err(|_| {
            let _ = fs::remove_file(&dest); // 失败或取消：删掉半截的压缩包
        })
    })))
}

/// 把 src（文件或整个文件夹，压缩包里以它的名字为顶层）压缩到 dest。level 为 None 时只打包不压缩。
/// 符号链接跳过。
fn zip_tree(src: &Path, dest: &Path, level: Option<i32>, p: &Progress) -> io::Result<String> {
    use zip::write::FileOptions;
    use zip::CompressionMethod;
    p.total.store(tree_size(src), Ordering::Relaxed);
    let base = src.parent().unwrap_or(Path::new("/"));
    let file = fs::File::options().write(true).create_new(true).open(dest)?;
    let mut zip = zip::ZipWriter::new(io::BufWriter::with_capacity(4 << 20, file));
    let method = if level.is_some() { CompressionMethod::Deflated } else { CompressionMethod::Stored };
    let mut buf = vec![0u8; 1 << 20];
    for entry in walkdir::WalkDir::new(src).sort_by_file_name() {
        let entry = entry?;
        let name = entry.path().strip_prefix(base).unwrap_or(entry.path()).to_string_lossy().into_owned();
        let meta = entry.metadata()?;
        let opts = FileOptions::default()
            .compression_method(method)
            .compression_level(level)
            .unix_permissions(meta.mode() & 0o7777)
            .large_file(meta.len() >= u32::MAX as u64);
        if entry.file_type().is_dir() {
            zip.add_directory(name, opts)?;
        } else if entry.file_type().is_file() {
            zip.start_file(name, opts)?;
            let mut from = fs::File::open(entry.path())?;
            loop {
                let n = from.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                zip.write_all(&buf[..n])?;
                p.add(n as u64)?;
            }
        }
    }
    zip.finish()?.flush()?;
    Ok(dest.display().to_string())
}

/// dest 下与 src 同名、但不和已有文件冲突的路径：`a.txt` → `a (2).txt`
fn free_name(dest: &Path, src: &Path) -> PathBuf {
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let first = dest.join(&name);
    if first.symlink_metadata().is_err() {
        return first;
    }
    let is_dir = src.is_dir();
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && !is_dir => (&name[..i], &name[i..]),
        _ => (name.as_str(), ""),
    };
    (2..).map(|n| dest.join(format!("{stem} ({n}){ext}"))).find(|p| p.symlink_metadata().is_err()).unwrap()
}

fn tree_size(path: &Path) -> u64 {
    walkdir::WalkDir::new(path)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(|e| e.metadata().map(|m| m.len()).unwrap_or(0))
        .sum()
}

fn remove_any(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => Ok(()),
    }
}

/// 复制文件 / 文件夹（保留权限；符号链接复制成链接）
fn copy_tree(src: &Path, dst: &Path, p: &Progress) -> io::Result<()> {
    let meta = src.symlink_metadata()?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(src)?, dst)
    } else if ft.is_dir() {
        fs::create_dir(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_tree(&entry.path(), &dst.join(entry.file_name()), p)?;
        }
        fs::set_permissions(dst, meta.permissions())
    } else {
        let mut from = fs::File::open(src)?;
        let mut to = fs::File::create(dst)?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            to.write_all(&buf[..n])?;
            p.add(n as u64)?;
        }
        fs::set_permissions(dst, meta.permissions())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_tree_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("zt-{}", std::process::id()));
        let src = tmp.join("folder");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.txt"), b"hello").unwrap();
        fs::write(src.join("sub/b.bin"), vec![7u8; 3 << 20]).unwrap();
        let dest = tmp.join("folder.zip");
        let p = Progress::default();
        zip_tree(&src, &dest, Some(6), &p).unwrap();
        assert_eq!(p.done.load(Ordering::Relaxed), 5 + (3 << 20));
        let mut z = zip::ZipArchive::new(fs::File::open(&dest).unwrap()).unwrap();
        let mut s = String::new();
        z.by_name("folder/a.txt").unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s, "hello");
        assert_eq!(z.by_name("folder/sub/b.bin").unwrap().size(), 3 << 20);
        assert!(zip_tree(&src, &dest, None, &p).is_err()); // 不覆盖已有文件
        fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn paste_copy_move_and_names() {
        let root = std::env::temp_dir().join(format!("fileops-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (a, b) = (root.join("a"), root.join("b"));
        fs::create_dir_all(a.join("sub")).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("x.txt"), b"hello").unwrap();
        fs::write(a.join("sub/y.bin"), vec![7u8; 3000]).unwrap();
        let p = Progress::default();

        // 复制文件夹两次：第二次自动改名
        paste_all(&[a.clone()], &b, false, &p).unwrap();
        paste_all(&[a.clone()], &b, false, &p).unwrap();
        assert_eq!(fs::read(b.join("a/sub/y.bin")).unwrap().len(), 3000);
        assert!(b.join("a (2)/x.txt").exists());
        assert_eq!(p.done.load(Ordering::Relaxed), 2 * 3005);

        // 同名文件：x.txt → x (2).txt；移动后来源消失
        fs::write(b.join("x.txt"), b"old").unwrap();
        paste_all(&[a.join("x.txt")], &b, true, &p).unwrap();
        assert_eq!(fs::read(b.join("x (2).txt")).unwrap(), b"hello");
        assert!(!a.join("x.txt").exists());

        // 移动到原来的文件夹：不动
        paste_all(&[a.join("sub")], &a, true, &p).unwrap();
        assert!(a.join("sub/y.bin").exists());

        // 校验
        let p = Progress::default();
        assert_eq!(hash_file(&b.join("x (2).txt"), "md5", &p).unwrap(), "5d41402abc4b2a76b9719d911017c592");
        assert_eq!(hash_file(&b.join("x (2).txt"), "crc32", &p).unwrap(), "3610A686");

        // 取消：任务报 Interrupted
        let p = Progress::default();
        p.cancel.store(true, Ordering::Relaxed);
        let e = paste_all(&[a.join("sub")], &root, false, &p).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Interrupted);
        assert!(!root.join("sub").exists());

        fs::remove_dir_all(&root).unwrap();
    }
}
