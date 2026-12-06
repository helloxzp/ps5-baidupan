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
            tokio::task::spawn_blocking(move || resume_leftover_deletes(&listed));
            Ok(Json(ApiResponse::success(response)))
        }
        Err(e) => {
            error!("列出本地文件失败: {}", e);
            Ok(Json(ApiResponse::error(500, format!("列出本地文件失败: {}", e))))
        }
    }
}

/// 删文件夹：先改成隐藏名 `.__deleting-<纳秒>-<原名>`（原位置立刻空出来，列表里也看不见），再在后台删。
/// PS5 上删一个文件要几毫秒，几万个文件的文件夹要删好几分钟，不能让请求一直等着。改名失败就返回错误，什么都不删。
pub fn delete_in_background(dir: &std::path::Path) -> std::io::Result<()> {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let trash_name = std::ffi::OsString::from(format!("{}{nanos}-{name}", crate::filesystem::DELETING_PREFIX));
    let trash = dir.with_file_name(&trash_name);
    crate::filesystem::DELETING.lock().unwrap().insert(trash_name.clone());
    if let Err(e) = std::fs::rename(dir, &trash) {
        crate::filesystem::DELETING.lock().unwrap().remove(&trash_name);
        return Err(e);
    }
    spawn_remove(trash, trash_name);
    Ok(())
}

fn spawn_remove(trash: std::path::PathBuf, trash_name: std::ffi::OsString) {
    std::thread::spawn(move || {
        let r = if trash.is_dir() { std::fs::remove_dir_all(&trash) } else { std::fs::remove_file(&trash) };
        if let Err(e) = r {
            error!("后台删除失败 {}: {}", trash.display(), e);
        }
        crate::filesystem::DELETING.lock().unwrap().remove(&trash_name);
    });
}

/// 接着删 `dir` 里删到一半的残骸（payload 中途退出留下的 `.__deleting-…`）
fn resume_leftover_deletes(dir: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(crate::filesystem::DELETING_PREFIX) {
            continue;
        }
        if crate::filesystem::DELETING.lock().unwrap().insert(name.clone()) {
            tracing::info!("接着删除上次没删完的 {}", entry.path().display());
            spawn_remove(entry.path(), name);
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
            error!("路径不可删除: {}", path_str);
            failed_paths.push(path_str.clone());
            continue;
        };

        // 符号链接只删链接本身；文件夹在后台删
        let result = if canonical.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            delete_in_background(&canonical)
        } else {
            std::fs::remove_file(&canonical)
        };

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
pub(crate) async fn resolve(state: &AppState, path: &str, all: bool) -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(path);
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
    match tower_http::services::ServeFile::new(&path).with_buf_chunk_size(4 << 20).try_call(req).await {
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

    let result: std::io::Result<u64> = async {
        let mut file = tokio::fs::File::create(&temp).await?;
        let mut stream = body.into_data_stream();
        let mut written = 0u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(std::io::Error::other)?;
            file.write_all(&chunk).await?;
            written += chunk.len() as u64;
            // 上传期间同样阻止主机自动待机
            crate::downloader::scheduler::TRANSFER_ROUNDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        file.flush().await?;
        Ok(written)
    }
    .await;

    match result {
        Ok(n) if !target.exists() => match tokio::fs::rename(&temp, &target).await {
            Ok(()) => {
                info!("上传完成: {} ({} 字节)", target.display(), n);
                Json(ApiResponse::success(target.display().to_string()))
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&temp).await;
                Json(ApiResponse::error(500, format!("保存失败: {e}")))
            }
        },
        Ok(_) => {
            let _ = tokio::fs::remove_file(&temp).await;
            Json(ApiResponse::error(409, format!("已存在同名文件: {name}")))
        }
        Err(e) => {
            error!("上传失败 {}: {}", target.display(), e);
            let _ = tokio::fs::remove_file(&temp).await;
            Json(ApiResponse::error(500, format!("上传失败: {e}")))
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
    let target = path.with_file_name(name);
    if target.symlink_metadata().is_ok() {
        return Json(ApiResponse::error(409, format!("已存在同名文件: {name}")));
    }
    match std::fs::rename(&path, &target) {
        Ok(()) => {
            info!("重命名: {} -> {}", path.display(), target.display());
            Json(ApiResponse::success(target.display().to_string()))
        }
        Err(e) => Json(ApiResponse::error(500, format!("重命名失败: {e}"))),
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

#[cfg(test)]
mod delete_tests {
    #[test]
    fn delete_in_background_frees_name_then_removes() {
        let base = std::env::temp_dir().join(format!("bgdel-{}", std::process::id()));
        let dir = base.join("victim");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for i in 0..50 {
            std::fs::write(dir.join("sub").join(i.to_string()), b"x").unwrap();
        }
        super::delete_in_background(&dir).unwrap();
        assert!(!dir.exists(), "原位置应立刻空出来");
        for _ in 0..100 {
            if std::fs::read_dir(&base).unwrap().next().is_none() {
                std::fs::remove_dir(&base).unwrap();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("后台没删完");
    }
}
