//! 一键解压的任务接口（`archive` 特性）。压缩包须在下载目录内（同本地文件页）。

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock, Mutex};

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::archive::{self, Progress};
use crate::server::handlers::ApiResponse;
use crate::server::AppState;

struct Job {
    id: String,
    archive: String,
    status: &'static str,
    dest: Option<String>,
    error: Option<String>,
    error_code: Option<&'static str>,
    progress: Arc<Progress>,
}

// ponytail: 进程内的任务列表，重启即清空；只保留最近 20 个。
static JOBS: LazyLock<Mutex<Vec<Job>>> = LazyLock::new(|| Mutex::new(Vec::new()));

#[derive(Serialize)]
pub struct JobView {
    id: String,
    archive: String,
    /// running / done / failed / cancelled
    status: &'static str,
    dest: Option<String>,
    error: Option<String>,
    /// password_required / wrong_password / no_space / ...（见 archive::Error::code）
    error_code: Option<&'static str>,
    done_bytes: u64,
    total_bytes: u64,
}

#[derive(Deserialize)]
pub struct ExtractRequest {
    path: String,
    #[serde(default)]
    password: Option<String>,
}

pub async fn start_extract(
    State(state): State<AppState>,
    Json(req): Json<ExtractRequest>,
) -> Json<ApiResponse<String>> {
    let download_dir = state.config.read().await.download.download_dir.clone();
    let download_dir = download_dir.canonicalize().unwrap_or(download_dir);
    let path = match PathBuf::from(&req.path).canonicalize() {
        Ok(p) if p.starts_with(&download_dir) && p.is_file() => p,
        _ => return Json(ApiResponse::error(400, "只能解压下载目录里的文件".to_string())),
    };
    if archive::detect(&path).is_none() {
        return Json(ApiResponse::error(400, archive::Error::Unsupported.to_string()));
    }

    let id = uuid::Uuid::new_v4().to_string();
    let progress = Arc::new(Progress::default());
    {
        let mut jobs = JOBS.lock().unwrap();
        jobs.insert(
            0,
            Job {
                id: id.clone(),
                archive: path.display().to_string(),
                status: "running",
                dest: None,
                error: None,
                error_code: None,
                progress: progress.clone(),
            },
        );
        while jobs.len() > 20 {
            jobs.pop();
        }
    }
    tracing::info!("开始解压: {}", path.display());

    let job_id = id.clone();
    let password = req.password.filter(|p| !p.is_empty());
    tokio::task::spawn_blocking(move || {
        let result = archive::extract(&path, password.as_deref(), &progress);
        let mut jobs = JOBS.lock().unwrap();
        let Some(job) = jobs.iter_mut().find(|j| j.id == job_id) else { return };
        match result {
            Ok(dest) => {
                tracing::info!("解压完成: {} -> {}", path.display(), dest.display());
                job.status = "done";
                job.dest = Some(dest.display().to_string());
            }
            Err(e) => {
                tracing::warn!("解压失败: {}: {}", path.display(), e);
                job.status = if matches!(e, archive::Error::Cancelled) { "cancelled" } else { "failed" };
                job.error_code = Some(e.code());
                job.error = Some(e.to_string());
            }
        }
    });
    Json(ApiResponse::success(id))
}

pub async fn list_jobs() -> Json<ApiResponse<Vec<JobView>>> {
    let jobs = JOBS.lock().unwrap();
    let views = jobs
        .iter()
        .map(|j| JobView {
            id: j.id.clone(),
            archive: j.archive.clone(),
            status: j.status,
            dest: j.dest.clone(),
            error: j.error.clone(),
            error_code: j.error_code,
            done_bytes: j.progress.bytes(),
            total_bytes: j.progress.total.load(Ordering::Relaxed),
        })
        .collect();
    Json(ApiResponse::success(views))
}

pub async fn cancel_job(Path(id): Path<String>) -> Json<ApiResponse<String>> {
    let jobs = JOBS.lock().unwrap();
    match jobs.iter().find(|j| j.id == id && j.status == "running") {
        Some(j) => {
            j.progress.cancel.store(true, Ordering::Relaxed);
            Json(ApiResponse::success("cancelling".to_string()))
        }
        None => Json(ApiResponse::error(404, "没有这个进行中的解压任务".to_string())),
    }
}
