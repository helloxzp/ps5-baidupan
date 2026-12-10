//! 一键解压的任务接口（`archive` 特性）。压缩包须在下载目录内（同本地文件页）。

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
    /// 解压到哪个目录（不填 = 压缩包所在目录）
    #[serde(default)]
    dest_dir: Option<String>,
    /// 解压出的文件夹名（不填 = 压缩包名去掉扩展名）；重名时自动加 " (2)"
    #[serde(default)]
    folder: Option<String>,
}

pub async fn start_extract(
    State(state): State<AppState>,
    axum::extract::Query(scope): axum::extract::Query<crate::server::handlers::local_files::Scope>,
    Json(req): Json<ExtractRequest>,
) -> Json<ApiResponse<String>> {
    let path = match crate::server::handlers::local_files::resolve(&state, &req.path, scope.all).await {
        Some(p) if p.is_file() => p,
        _ => return Json(ApiResponse::error(400, "文件不存在或不在下载目录内".to_string())),
    };
    let dir = match req.dest_dir.as_deref().filter(|d| !d.trim().is_empty()) {
        Some(d) => match crate::server::handlers::local_files::resolve(&state, d, scope.all).await {
            Some(p) if p.is_dir() => p,
            _ => return Json(ApiResponse::error(400, "解压位置不存在或不在下载目录内".to_string())),
        },
        None => path.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
    };
    if !crate::server::handlers::local_files::writable(&dir, false, scope.all) {
        return Json(ApiResponse::error(403, crate::server::handlers::local_files::READ_ONLY.to_string()));
    }
    let folder = req.folder.map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).unwrap_or_else(|| archive::folder_name(&path));
    if folder.contains('/') || folder.contains('\\') || folder == "." || folder == ".." {
        return Json(ApiResponse::error(400, "文件夹名不能含 / 或 \\".to_string()));
    }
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
        // 不提优先级（不要 nice -20）：-20 下的大量磁盘读写两次赶上 PS5 死机，而解压主线程只用 ~20% CPU，提了也不快。
        let mut result = archive::extract(&path, Some((&dir, &folder)), password.as_deref(), &progress);
        // 主机待机时停下的：唤醒、外接盘回来后删掉解了一半的文件夹，从头再解（不在待机中途碰外接盘）
        while matches!(result, Err(archive::Error::Standby)) && !progress.cancel_requested() {
            tracing::info!("解压因主机待机停下，等唤醒后重新解压: {}", path.display());
            while !(crate::downloader::scheduler::external_ready(&path) && crate::downloader::scheduler::external_ready(&dir))
                && !progress.cancel_requested()
            {
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
            if progress.cancel_requested() {
                if let Some(dest) = progress.dest.lock().unwrap().take() {
                    let _ = crate::filesystem::delete::delete(&dest);
                }
                result = Err(archive::Error::Cancelled);
                break;
            }
            if let Some(dest) = progress.dest.lock().unwrap().take() {
                let _ = crate::filesystem::delete::delete(&dest);
            }
            progress.restart();
            result = archive::extract(&path, Some((&dir, &folder)), password.as_deref(), &progress);
        }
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

/// `path` 和进行中的解压有关：是解压目标文件夹（或其上级 / 其中的文件），或是压缩包本身（或其上级）。
pub fn busy(path: &std::path::Path) -> bool {
    let jobs = JOBS.lock().unwrap();
    jobs.iter().filter(|j| j.status == "running").any(|j| {
        let dest = j.progress.dest.lock().unwrap().clone();
        std::path::Path::new(&j.archive).starts_with(path)
            || dest.is_some_and(|d| d.starts_with(path) || path.starts_with(&d))
    })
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
            j.progress.request_cancel();
            Json(ApiResponse::success("cancelling".to_string()))
        }
        None => Json(ApiResponse::error(404, "没有这个进行中的解压任务".to_string())),
    }
}
