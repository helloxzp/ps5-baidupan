use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use tracing::{error, info};

use crate::filesystem::{
    FilesystemConfig, FilesystemService, ListRequest, ListResponse, SortField, SortOrder,
};
use crate::server::handlers::ApiResponse;
use crate::server::AppState;

#[derive(Debug, Deserialize)]
pub struct LocalFileListQuery {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub page: usize,
    #[serde(default = "default_page_size")]
    pub page_size: usize,
    #[serde(default)]
    pub sort_field: SortField,
    #[serde(default)]
    pub sort_order: SortOrder,
}

fn default_page_size() -> usize {
    100
}

pub async fn list_local_files(
    State(state): State<AppState>,
    Query(query): Query<LocalFileListQuery>,
    Query(scope): Query<Scope>,
) -> Result<Json<ApiResponse<ListResponse>>, StatusCode> {
    let download_dir = download_dir(&state).await;
    let download_dir_str = if scope.all { "/".to_string() } else { download_dir.to_string_lossy().to_string() };

    // 全盘模式是文件管理器：隐藏文件、符号链接都要看得见
    let service = FilesystemService::new(FilesystemConfig {
        allowed_paths: vec![download_dir_str.clone()],
        default_path: Some(download_dir_str.clone()),
        show_hidden: scope.all,
        follow_symlinks: scope.all,
        ..Default::default()
    });

    let list_path = if query.path.is_empty() {
        download_dir_str
    } else {
        query.path.clone()
    };

    let req = ListRequest {
        path: list_path,
        page: query.page,
        page_size: query.page_size,
        sort_field: query.sort_field,
        sort_order: query.sort_order,
        keyword: None,
    };

    let listed = std::path::PathBuf::from(&req.path);
    match service.list_directory(&req) {
        Ok(response) => {
            tokio::task::spawn_blocking(move || crate::filesystem::delete::resume_leftovers(&listed));
            Ok(Json(ApiResponse::success(response)))
        }
        Err(e) => {
            error!("列出本地文件失败: {}", e);
            Ok(Json(ApiResponse::error(500, format!("列出本地文件失败: {}", e))))
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct DeleteLocalFilesRequest {
    pub paths: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct DeleteLocalFilesData {
    pub deleted_count: usize,
    pub failed_paths: Vec<String>,
}

pub async fn delete_local_files(
    State(state): State<AppState>,
    Query(scope): Query<Scope>,
    Json(request): Json<DeleteLocalFilesRequest>,
) -> Result<Json<ApiResponse<DeleteLocalFilesData>>, StatusCode> {
    info!("API: 删除本地文件 paths={:?}", request.paths);

    if request.paths.is_empty() {
        return Ok(Json(ApiResponse::error(400, "路径列表不能为空".to_string())));
    }

    let mut deleted_count = 0usize;
    let mut failed_paths = Vec::new();

    for path_str in &request.paths {
        let Some(canonical) = resolve(&state, path_str, scope.all).await.filter(|p| p.parent().is_some() && writable(p, true, scope.all) && !in_use(p)) else {
            // 已经不存在（例如同一个删除请求重复发了两次）：算删掉了，不报失败
            if crate::common::storage::io_path(std::path::Path::new(path_str)).symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
                info!("要删除的已经不存在，算作已删除: {}", path_str);
                deleted_count += 1;
                continue;
            }
            error!("路径不可删除: {}", path_str);
            failed_paths.push(path_str.clone());
            continue;
        };

        // 先改名藏起来、后台再删（符号链接只删链接本身）
        let result = crate::filesystem::delete::delete(&canonical);

        match result {
            Ok(()) => deleted_count += 1,
            Err(e) => {
                error!("删除失败 {}: {}", path_str, e);
                failed_paths.push(path_str.clone());
            }
        }
    }

    info!("本地文件删除完成: 成功={}, 失败={}", deleted_count, failed_paths.len());
    Ok(Json(ApiResponse::success(DeleteLocalFilesData {
        deleted_count,
        failed_paths,
    })))
}

// ===== 上传 / 下载到浏览器 =====

/// 规范化后仍在下载目录里的路径（解析符号链接）。
/// `?all=true`：本地文件页的「其他目录」模式，可以访问整个文件系统。
#[derive(Debug, Default, Deserialize)]
pub struct Scope {
    #[serde(default)]
    pub all: bool,
}

/// 正在解压，相关文件夹 / 压缩包暂时不能删除、改名或移走。
pub(crate) fn in_use(path: &std::path::Path) -> bool {
    #[cfg(feature = "archive")]
    return crate::server::handlers::archive::busy(path);
    #[cfg(not(feature = "archive"))]
    false
}

pub(crate) const IN_USE: &str = "正在解压，先取消解压再操作";

pub(crate) const READ_ONLY: &str = "这是系统目录，只能浏览；只有 /data、/user 和外接盘（/mnt/usb*、/mnt/ext*）里可以修改";

pub(crate) async fn download_dir(state: &AppState) -> std::path::PathBuf {
    let dir = state.config.read().await.download.download_dir.clone();
    dir.canonicalize().unwrap_or(dir)
}

/// 下载目录模式：规范化（解析符号链接）后须仍在下载目录内。
/// 全盘模式：任意已存在的绝对路径，不含 `..`；不解析最后一级符号链接，
/// 删除、改名、改权限作用在链接本身而不是它指向的地方。
/// 下载任务落在 /mnt/original_m2（M.2 原始挂载，待机不卸）时，先映射回 /mnt/ext1 视图再判断。
pub(crate) async fn resolve(state: &AppState, path: &str, all: bool) -> Option<std::path::PathBuf> {
    let p = &crate::common::storage::view_path(std::path::Path::new(path));
    if all {
        let clean = p.is_absolute() && !p.components().any(|c| matches!(c, std::path::Component::ParentDir));
        return (clean && p.symlink_metadata().is_ok()).then(|| p.to_path_buf());
    }
    let dir = download_dir(state).await;
    p.canonicalize().ok().filter(|p| p.starts_with(&dir))
}

/// 全盘模式下哪些地方可以改动（删除 / 改名 / 新建 / 上传 / 改权限 / 移动 / 粘贴目标）：
/// 只有用户数据区 `/data`、`/user` 和外接盘 `/mnt/usbN`、`/mnt/extN`，其余系统目录只读（同 ps5upload）。
/// strict：改动对象本身，不能是这几个区的根目录；否则（目标文件夹）可以是根目录。
/// 路径和它解析符号链接后的真实位置都要在区内，防止经链接改到系统目录。
pub(crate) fn writable(path: &std::path::Path, strict: bool, all: bool) -> bool {
    if !all {
        return true; // 下载目录模式：resolve 已限定在下载目录内
    }
    let real = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => parent.canonicalize().map(|p| p.join(name)),
        _ => path.canonicalize(),
    };
    in_user_area(path, strict) && real.is_ok_and(|r| in_user_area(&r, strict))
}

fn in_user_area(path: &std::path::Path, strict: bool) -> bool {
    use std::path::Component::{Normal, RootDir};
    let parts: Vec<_> = path.components().collect();
    let name = |i: usize| match parts.get(i) {
        Some(Normal(n)) => n.to_str(),
        _ => None,
    };
    if parts.first() != Some(&RootDir) {
        return false;
    }
    let root_len = match (name(1), name(2)) {
        (Some("data" | "user"), _) => 2,
        (Some("mnt"), Some(dev)) => {
            let digits = dev.strip_prefix("usb").or_else(|| dev.strip_prefix("ext"));
            if !digits.is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())) {
                return false;
            }
            3
        }
        _ => return false,
    };
    if strict { parts.len() > root_len } else { parts.len() >= root_len }
}

#[derive(Serialize)]
pub struct Volume {
    path: String,
    free_bytes: u64,
    total_bytes: u64,
}

/// 系统目录的磁盘列表：`/data` 加上已挂载的外接盘 `/mnt/usbN`、`/mnt/extN`，带剩余 / 总容量。
/// 判断挂载：挂载点和 `/mnt` 不在同一设备上（没插盘时目录可能还在，但还是 /mnt 那个设备）。
pub async fn volumes() -> Json<ApiResponse<Vec<Volume>>> {
    Json(ApiResponse::success(tokio::task::spawn_blocking(list_volumes).await.unwrap_or_default()))
}

fn list_volumes() -> Vec<Volume> {
    use std::os::unix::fs::MetadataExt;
    let mnt_dev = std::fs::metadata("/mnt").map(|m| m.dev()).ok();
    let mut mounts: Vec<std::path::PathBuf> = std::fs::read_dir("/mnt")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| in_user_area(p, false) && std::fs::metadata(p).is_ok_and(|m| Some(m.dev()) != mnt_dev))
        .collect();
    mounts.sort();
    std::iter::once(std::path::PathBuf::from("/data"))
        .chain(mounts)
        .filter_map(|p| {
            let (free_bytes, total_bytes) = statvfs(&p)?;
            Some(Volume { path: p.display().to_string(), free_bytes, total_bytes })
        })
        .collect()
}

fn statvfs(dir: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let unit = s.f_frsize as u64;
    Some((s.f_bavail as u64 * unit, s.f_blocks as u64 * unit))
}

/// 单级文件名：非空、不含路径分隔符、不是 . / ..
pub(crate) fn plain_name(name: &str) -> bool {
    let mut parts = std::path::Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None)) && !name.contains('\\')
}

#[derive(Debug, Deserialize)]
pub struct DownloadLocalFileQuery {
    pub path: String,
    /// 预览：不加附件头，浏览器直接显示
    #[serde(default)]
    pub inline: bool,
}

/// `GET /local-files/download?path=`：把文件发给浏览器（支持断点续传）。
/// 浏览器直接打开这个地址时带不了 Authorization 头，前端先把令牌写进 Cookie。
pub async fn download_local_file(
    State(state): State<AppState>,
    Query(query): Query<DownloadLocalFileQuery>,
    Query(scope): Query<Scope>,
    req: axum::extract::Request,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(path) = resolve(&state, &query.path, scope.all).await.filter(|p| p.is_file()) else {
        return (StatusCode::NOT_FOUND, "文件不存在或不在下载目录内").into_response();
    };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // 每次读 4 MB（默认 64 KB）：PS5 上每次读开销大，少读几次。实测 Wi-Fi 下速度不变（卡在网络），有线网时才可能有差别
    // 用读写路径打开：M.2 上的文件从原始挂载读，句柄不挂在待机会卸掉的沙盒上（见 common::storage::io_path）
    match tower_http::services::ServeFile::new(crate::common::storage::io_path(&path)).with_buf_chunk_size(4 << 20).try_call(req).await {
        Ok(resp) if query.inline => resp.map(axum::body::Body::new),
        Ok(mut resp) => {
            let disposition = format!("attachment; filename*=UTF-8''{}", urlencoding::encode(&name));
            if let Ok(v) = disposition.parse() {
                resp.headers_mut().insert(axum::http::header::CONTENT_DISPOSITION, v);
            }
            resp.map(axum::body::Body::new)
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub struct UploadLocalFileQuery {
    /// 目标文件夹（须在下载目录内）
    pub dir: String,
    pub name: String,
}

/// `PUT /local-files/upload?dir=&name=`，请求体就是文件内容（流式写盘，不限大小）。
/// 先写 `<name>.uploading`，完成后改名；同名文件已存在则拒绝，不覆盖。
pub async fn upload_local_file(
    State(state): State<AppState>,
    Query(query): Query<UploadLocalFileQuery>,
    Query(scope): Query<Scope>,
    body: axum::body::Body,
) -> Json<ApiResponse<String>> {
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;

    let Some(dir) = resolve(&state, &query.dir, scope.all).await.filter(|p| p.is_dir()) else {
        return Json(ApiResponse::error(400, "目标文件夹不存在或不在下载目录内".to_string()));
    };
    if !writable(&dir, false, scope.all) {
        return Json(ApiResponse::error(403, READ_ONLY.to_string()));
    };
    let name = query.name.trim();
    if !plain_name(name) {
        return Json(ApiResponse::error(400, format!("文件名不合法: {name}")));
    }
    let target = dir.join(name);
    if target.exists() {
        return Json(ApiResponse::error(409, format!("已存在同名文件: {name}")));
    }
    let temp = dir.join(format!("{name}.uploading"));
    info!("上传本地文件: {}", target.display());
    // 读写用 io_path（M.2 走原始挂载，待机能继续）；返回给页面的仍是 target（/mnt/ext1 视图）
    let (temp, target_io) = (crate::common::storage::io_path(&temp), crate::common::storage::io_path(&target));

    let result: std::io::Result<u64> = async {
        // 网络上一块只有十几 KB，攒满 4 MB 才写一次盘：PS5 上每次写盘开销大（下载那边也是每次读 4 MB）
        let mut file = tokio::io::BufWriter::with_capacity(4 << 20, tokio::fs::File::create(&temp).await?);
        let mut stream = body.into_data_stream();
        let mut written = 0u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(std::io::Error::other)?;
            if crate::common::storage::must_stop(&temp) {
                return Err(std::io::Error::other("主机进入待机，上传已中断，唤醒后请重新上传"));
            }
            file.write_all(&chunk).await?;
            written += chunk.len() as u64;
            // 上传期间同样阻止主机自动待机
            crate::downloader::scheduler::TRANSFER_ROUNDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            crate::common::storage::note_io(&temp);
        }
        file.flush().await?;
        Ok(written)
    }
    .await;

    match result {
        Ok(n) => match crate::filesystem::ops::rename_path(&temp, &target_io) {
            Ok(()) => {
                info!("上传完成: {} ({} 字节)", target.display(), n);
                Json(ApiResponse::success(target.display().to_string()))
            }
            Err(e) => {
                let _ = crate::filesystem::delete::delete_file(&temp);
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    Json(ApiResponse::error(409, format!("已存在同名文件: {name}")))
                } else {
                    Json(ApiResponse::error(500, format!("保存失败: {}", crate::common::zh_err(&e))))
                }
            }
        },
        Err(e) => {
            error!("上传失败 {}: {}", target.display(), e);
            let _ = crate::filesystem::delete::delete_file(&temp);
            Json(ApiResponse::error(500, format!("上传失败: {}", crate::common::zh_err(&e))))
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct RenameLocalFileRequest {
    pub path: String,
    pub new_name: String,
}

/// `POST /local-files/rename {path, new_name}`：同一文件夹内改名，不覆盖已有文件。
pub async fn rename_local_file(
    State(state): State<AppState>,
    Query(scope): Query<Scope>,
    Json(req): Json<RenameLocalFileRequest>,
) -> Json<ApiResponse<String>> {
    let download_dir = download_dir(&state).await;
    let Some(path) = resolve(&state, &req.path, scope.all).await.filter(|p| *p != download_dir && p.parent().is_some()) else {
        return Json(ApiResponse::error(400, "文件不存在或不能重命名".to_string()));
    };
    if !writable(&path, true, scope.all) {
        return Json(ApiResponse::error(403, READ_ONLY.to_string()));
    }
    if in_use(&path) {
        return Json(ApiResponse::error(409, IN_USE.to_string()));
    }
    let name = req.new_name.trim();
    if !plain_name(name) {
        return Json(ApiResponse::error(400, format!("文件名不合法: {name}")));
    }
    match crate::filesystem::ops::rename(&path, name) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Json(ApiResponse::error(409, format!("已存在同名文件: {name}")))
        }
        Ok(target) => {
            info!("重命名: {} -> {}", path.display(), target.display());
            Json(ApiResponse::success(target.display().to_string()))
        }
        Err(e) => Json(ApiResponse::error(500, format!("重命名失败: {}", crate::common::zh_err(&e)))),
    }
}

#[cfg(test)]
mod tests {
    use super::in_user_area;
    use std::path::Path;

    #[test]
    fn user_area_rules() {
        for (p, strict, ok) in [
            ("/data", false, true),
            ("/data", true, false),
            ("/data/a", true, true),
            ("/user/home/x", true, true),
            ("/mnt/usb0", false, true),
            ("/mnt/usb0", true, false),
            ("/mnt/usb12/g", true, true),
            ("/mnt/ext1/a", true, true),
            ("/mnt/usbx/a", true, false),
            ("/mnt/sandbox/a", true, false),
            ("/system/a", true, false),
            ("/", false, false),
            ("/database", false, false),
        ] {
            assert_eq!(in_user_area(Path::new(p), strict), ok, "{p} strict={strict}");
        }
    }
}

