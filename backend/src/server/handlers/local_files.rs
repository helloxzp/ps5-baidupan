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
) -> Result<Json<ApiResponse<ListResponse>>, StatusCode> {
    let download_dir = state.config.read().await.download.download_dir.clone();
    let download_dir = download_dir.canonicalize().unwrap_or(download_dir);

    let download_dir_str = download_dir.to_string_lossy().to_string();

    let service = FilesystemService::new(FilesystemConfig {
        allowed_paths: vec![download_dir_str.clone()],
        default_path: Some(download_dir_str.clone()),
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

    match service.list_directory(&req) {
        Ok(response) => Ok(Json(ApiResponse::success(response))),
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
    Json(request): Json<DeleteLocalFilesRequest>,
) -> Result<Json<ApiResponse<DeleteLocalFilesData>>, StatusCode> {
    info!("API: 删除本地文件 paths={:?}", request.paths);

    if request.paths.is_empty() {
        return Ok(Json(ApiResponse::error(400, "路径列表不能为空".to_string())));
    }

    let download_dir = state.config.read().await.download.download_dir.clone();
    let download_dir = download_dir.canonicalize().unwrap_or(download_dir);

    let mut deleted_count = 0usize;
    let mut failed_paths = Vec::new();

    for path_str in &request.paths {
        let path = std::path::Path::new(path_str);
        let canonical = match path.canonicalize() {
            Ok(p) => p,
            Err(_) => {
                failed_paths.push(path_str.clone());
                continue;
            }
        };

        if !canonical.starts_with(&download_dir) {
            error!("路径不在下载目录内: {}", path_str);
            failed_paths.push(path_str.clone());
            continue;
        }

        let result = if canonical.is_dir() {
            std::fs::remove_dir_all(&canonical)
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
async fn inside_download_dir(state: &AppState, path: &str) -> Option<std::path::PathBuf> {
    let download_dir = state.config.read().await.download.download_dir.clone();
    let download_dir = download_dir.canonicalize().unwrap_or(download_dir);
    std::path::Path::new(path).canonicalize().ok().filter(|p| p.starts_with(&download_dir))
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
    req: axum::extract::Request,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(path) = inside_download_dir(&state, &query.path).await.filter(|p| p.is_file()) else {
        return (StatusCode::NOT_FOUND, "文件不在下载目录内").into_response();
    };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match tower_http::services::ServeFile::new(&path).try_call(req).await {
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
    body: axum::body::Body,
) -> Json<ApiResponse<String>> {
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;

    let Some(dir) = inside_download_dir(&state, &query.dir).await.filter(|p| p.is_dir()) else {
        return Json(ApiResponse::error(400, "只能上传到下载目录里".to_string()));
    };
    let name = query.name.trim();
    let mut parts = std::path::Path::new(name).components();
    let plain_name = matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None));
    if !plain_name || name.contains('\\') {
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
    Json(req): Json<RenameLocalFileRequest>,
) -> Json<ApiResponse<String>> {
    let download_dir = state.config.read().await.download.download_dir.clone();
    let download_dir = download_dir.canonicalize().unwrap_or(download_dir);
    let Some(path) = inside_download_dir(&state, &req.path).await.filter(|p| *p != download_dir) else {
        return Json(ApiResponse::error(400, "只能重命名下载目录里的文件".to_string()));
    };
    let name = req.new_name.trim();
    let mut parts = std::path::Path::new(name).components();
    let plain_name = matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None));
    if !plain_name || name.contains('\\') {
        return Json(ApiResponse::error(400, format!("文件名不合法: {name}")));
    }
    let target = path.with_file_name(name);
    if target.exists() {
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
