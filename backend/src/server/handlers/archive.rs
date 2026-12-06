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
    /// 本进程累计 CPU 时间（毫秒）：和墙钟对比，看解压是卡在 CPU 还是磁盘
    cpu_ms: u64,
    /// 本进程累计缺页（需要读盘 / 换入的）次数：看解压是否在等内存换入
    major_faults: u64,
    /// 本进程常驻内存峰值（MiB）
    max_rss_mib: u64,
    /// 解压线程（UnRAR 解压主线程）累计 CPU 毫秒
    thread_cpu_ms: u64,
}

/// (CPU 毫秒, 硬缺页次数, 常驻内存峰值 MiB)
fn process_usage() -> (u64, u64, u64) {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) } != 0 {
        return (0, 0, 0);
    }
    let ms = |t: libc::timeval| t.tv_sec as u64 * 1000 + t.tv_usec as u64 / 1000;
    (ms(ru.ru_utime) + ms(ru.ru_stime), ru.ru_majflt as u64, ru.ru_maxrss as u64 / 1024) // maxrss 单位 KiB
}

#[derive(Deserialize)]
pub struct ExtractRequest {
    path: String,
    #[serde(default)]
    password: Option<String>,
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
    if !path.parent().is_some_and(|d| crate::server::handlers::local_files::writable(d, false, scope.all)) {
        return Json(ApiResponse::error(403, crate::server::handlers::local_files::READ_ONLY.to_string()));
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
        // 抢 CPU：nice -20（同 unrar-ps5）。FreeBSD 的 nice 按进程算，整个 payload 都会提高优先级。
        // ponytail: 解压完不还原；只有和游戏抢 CPU 时才有区别。
        let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, -20) };
        tracing::info!("解压提高优先级 nice -20: {}", if rc == 0 { "成功".to_string() } else { std::io::Error::last_os_error().to_string() });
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
    let (cpu_ms, major_faults, max_rss_mib) = process_usage();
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
            cpu_ms,
            major_faults,
            max_rss_mib,
            thread_cpu_ms: j.progress.thread_cpu_ms(),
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
