//! PS5 版：把下载目录里的 .pkg 安装到本机。
//!
//! 做法：本服务在 `http://127.0.0.1:<端口>/pkg-serve/<随机令牌>.pkg` 上提供这个文件（支持
//! Range），再把这个地址交给系统的 `sceAppInstUtilInstallByPackage`。系统接受后在后台自己
//! 下载安装（进度在主机的通知 / 下载队列里），所以安装完成前 payload 不能退出。
//! 结构布局按公开的 AppInstUtil ABI 自行实现。

use std::collections::HashMap;
use std::ffi::{c_char, CString};
use std::io::Read;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;

use crate::server::handlers::ApiResponse;
use crate::server::AppState;

// ---------------- Sony ABI ----------------

/// 6 个字符串指针之后 Sony 还会读 8 字节（必须为 0，否则走补丁流程被拒），后面留 0 作余量。
#[repr(C)]
struct MetaInfo {
    uri: *const c_char,
    ex_uri: *const c_char,
    playgo_scenario_id: *const c_char,
    content_id: *const c_char,
    content_name: *const c_char,
    icon_url: *const c_char,
    unknown_30: u64,
    reserved: [u64; 7],
}
const _: () = assert!(std::mem::size_of::<MetaInfo>() == 0x70);

#[repr(C)]
struct PkgInfo {
    content_id: [u8; 0x30],
    content_type: i32,
    content_platform: i32,
}

/// languages[30][8] + playgo_scenario_ids[64][3] + content_ids[64][0x30] + 6480 字节保留，全 0。
#[repr(C)]
struct PlayGoInfo([u8; 30 * 8 + 64 * 3 + 64 * 0x30 + 6480]);

#[repr(C)]
struct InstallError {
    code: i32,
    version: i32,
    description: [u8; 512],
    kind: [u8; 9],
}

/// sceAppInstUtilGetInstallStatus 的结果；末尾多留余量。
#[repr(C)]
struct InstallStatus {
    status: [u8; 16],
    src_type: [u8; 8],
    remain_time: u32,
    downloaded: u64,
    initial_chunk: u64,
    total: u64,
    promote_progress: u32,
    error: InstallError,
    local_copy_percent: i32,
    copy_only: bool,
    reserved: [u8; 256 + 256],
}

#[link(name = "SceAppInstUtil")]
extern "C" {
    fn sceAppInstUtilInitialize() -> i32;
    fn sceAppInstUtilInstallByPackage(meta: *mut MetaInfo, pkg: *mut PkgInfo, playgo: *mut PlayGoInfo) -> i32;
    fn sceAppInstUtilGetInstallStatus(content_id: *const c_char, status: *mut InstallStatus) -> i32;
}

fn c_str(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

// SDK 的 crt1.o 提供（ps5/kernel.h）
extern "C" {
    fn kernel_set_ucred_uid(pid: libc::pid_t, uid: libc::uid_t) -> i32;
    fn kernel_set_ucred_ruid(pid: libc::pid_t, uid: libc::uid_t) -> i32;
    fn kernel_set_ucred_svuid(pid: libc::pid_t, uid: libc::uid_t) -> i32;
    fn kernel_set_ucred_rgid(pid: libc::pid_t, gid: libc::gid_t) -> i32;
    fn kernel_set_ucred_svgid(pid: libc::pid_t, gid: libc::gid_t) -> i32;
    fn kernel_get_root_vnode() -> isize;
    fn kernel_set_proc_rootdir(pid: libc::pid_t, vnode: isize) -> i32;
    fn kernel_set_proc_jaildir(pid: libc::pid_t, vnode: isize) -> i32;
    fn kernel_set_ucred_authid(pid: libc::pid_t, authid: u64) -> i32;
    fn kernel_set_ucred_caps(pid: libc::pid_t, caps: *const u8) -> i32;
    fn kernel_set_ucred_attrs(pid: libc::pid_t, attrs: *const u8) -> i32;
}

/// 系统安装服务只接受有系统安装权限（authid）的进程发起的 http 安装。
fn escalate() -> bool {
    unsafe {
        let pid = libc::getpid();
        let mut ok = (kernel_set_ucred_uid(pid, 0) == 0)
            & (kernel_set_ucred_ruid(pid, 0) == 0)
            & (kernel_set_ucred_svuid(pid, 0) == 0)
            & (kernel_set_ucred_rgid(pid, 0) == 0)
            & (kernel_set_ucred_svgid(pid, 0) == 0);
        let root = kernel_get_root_vnode();
        if root != 0 {
            ok &= kernel_set_proc_rootdir(pid, root) == 0;
            ok &= kernel_set_proc_jaildir(pid, root) == 0;
        }
        ok &= kernel_set_ucred_authid(pid, 0x4801_0000_0000_0013) == 0; // SYSTEM_INSTALL
        ok &= kernel_set_ucred_caps(pid, [0xffu8; 16].as_ptr()) == 0;
        let mut attrs = [0u8; 32];
        attrs[0] = 0x80;
        ok &= kernel_set_ucred_attrs(pid, attrs.as_ptr()) == 0;
        ok
    }
}

/// 提权 + 初始化，整个进程只做一次。
fn ready() -> Result<(), String> {
    static READY: OnceLock<Result<(), String>> = OnceLock::new();
    READY
        .get_or_init(|| {
            if !escalate() {
                tracing::warn!("pkg 安装：部分提权失败，继续尝试");
            }
            match unsafe { sceAppInstUtilInitialize() } {
                0 => Ok(()),
                rc => Err(format!("安装服务初始化失败 0x{:08X}", rc as u32)),
            }
        })
        .clone()
}

/// 成功时返回安装服务回报的 content ID（PS5 包有时不回报，为空）
fn install(uri: &str, name: &str, icon_url: &str) -> Result<String, u32> {
    // Sony 可能在返回后还读这些字符串：故意泄漏（每次安装几十字节）
    let leak = |s: &str| CString::new(s).unwrap_or_default().into_raw() as *const c_char;
    let empty = leak("");
    let mut meta = MetaInfo {
        uri: leak(uri),
        ex_uri: empty,
        playgo_scenario_id: empty,
        content_id: empty,
        content_name: leak(name),
        icon_url: if icon_url.is_empty() { empty } else { leak(icon_url) },
        unknown_30: 0,
        reserved: [0; 7],
    };
    let mut pkg: PkgInfo = unsafe { std::mem::zeroed() };
    let mut playgo = Box::new(PlayGoInfo([0; std::mem::size_of::<PlayGoInfo>()]));
    match unsafe { sceAppInstUtilInstallByPackage(&mut meta, &mut pkg, &mut *playgo) } {
        0 => Ok(c_str(&pkg.content_id)),
        rc => Err(rc as u32),
    }
}

// ---------------- 安装进度 ----------------

struct Install {
    id: String,
    name: String,
    content_id: String,
    status: &'static str, // running / done / failed / untracked
    stage: String,
    done_bytes: u64,
    total_bytes: u64,
    error: Option<String>,
    unreadable: u32,
}

// ponytail: 进程内列表，重启即清空；只留最近 20 个。
static INSTALLS: LazyLock<Mutex<Vec<Install>>> = LazyLock::new(Default::default);

#[derive(serde::Serialize)]
pub struct InstallView {
    id: String,
    name: String,
    /// running / done / failed / untracked（系统没回报 content ID，进度只能在主机上看）
    status: &'static str,
    /// 系统的安装阶段（如 downloading / installing / playable）
    stage: String,
    done_bytes: u64,
    total_bytes: u64,
    error: Option<String>,
}

/// 查一次系统的安装状态，更新 job。
fn poll(job: &mut Install) {
    let id = CString::new(job.content_id.as_str()).unwrap_or_default();
    let mut st: InstallStatus = unsafe { std::mem::zeroed() };
    let rc = unsafe { sceAppInstUtilGetInstallStatus(id.as_ptr(), &mut st) };
    if rc != 0 {
        // 装完后会离开安装队列、查不到了：字节已经齐了就算完成
        job.unreadable += 1;
        if job.unreadable >= 10 {
            if job.total_bytes > 0 && job.done_bytes >= job.total_bytes {
                job.status = "done";
            } else {
                job.status = "failed";
                job.error = Some(format!("查不到安装状态 0x{:08X}，请看主机的通知", rc as u32));
            }
        }
        return;
    }
    job.unreadable = 0;
    job.stage = c_str(&st.status);
    job.done_bytes = st.downloaded;
    job.total_bytes = st.total;
    if st.error.code != 0 {
        let code = st.error.code as u32;
        let desc = c_str(&st.error.description);
        job.status = "failed";
        job.error = Some(match (hint(code), desc.is_empty()) {
            ("", true) => format!("安装失败 0x{code:08X}"),
            ("", false) => format!("安装失败 0x{code:08X}：{desc}"),
            (h, _) => format!("安装失败 0x{code:08X}：{h}"),
        });
    } else if job.stage == "playable" || job.stage == "completed" {
        job.status = "done";
    } else if job.stage == "error" {
        job.status = "failed";
        job.error = Some("安装失败，请看主机的通知".to_string());
    }
}

/// `GET /api/v1/pkg/jobs`：安装任务和进度（进行中的每次请求查一次系统）。
pub async fn list_installs() -> Json<ApiResponse<Vec<InstallView>>> {
    let views = tokio::task::spawn_blocking(|| {
        let mut jobs = INSTALLS.lock().unwrap();
        jobs.iter_mut()
            .map(|j| {
                if j.status == "running" {
                    poll(j);
                }
                InstallView {
                    id: j.id.clone(),
                    name: j.name.clone(),
                    status: j.status,
                    stage: j.stage.clone(),
                    done_bytes: j.done_bytes,
                    total_bytes: j.total_bytes,
                    error: j.error.clone(),
                }
            })
            .collect()
    })
    .await
    .unwrap_or_default();
    Json(ApiResponse::success(views))
}

fn hint(code: u32) -> &'static str {
    match code {
        0x80A30002 => "存储空间不足",
        0x80A30004 => "找不到对应的游戏本体",
        0x80A30008 => "安装包已损坏",
        0x80A30009 => "不支持的安装包类型",
        0x80A3000A => "需要先安装游戏本体",
        0x80A3000C => "这个游戏正在运行，请先关闭",
        0x80A3000D => "主机系统版本太低",
        0x80A3000F => "安装包与已安装内容的 ID 不一致",
        0x80A30011 => "版本不对（可能已安装相同或更新的版本）",
        0x80A30017 => "需要先安装附加内容",
        0x80A30019 => "补丁包无效",
        _ => "",
    }
}

// ---------------- 回环文件服务 ----------------

// ponytail: 令牌在 payload 退出前一直有效（128 位随机，只给本机系统用）；量大了再加过期。
static SERVED: LazyLock<Mutex<HashMap<String, PathBuf>>> = LazyLock::new(Default::default);

// 卡片封面图片：令牌 → (内容, Content-Type)。同 SERVED，只给本机系统读
static ICONS: LazyLock<Mutex<HashMap<String, (Vec<u8>, &'static str)>>> = LazyLock::new(Default::default);

/// `GET /pkg-icon/<令牌>`：给系统安装服务读卡片封面（不走 Web 认证，令牌即凭证）
pub async fn serve_icon(Path(file): Path<String>) -> Response {
    let token = file.split('.').next().unwrap_or(&file);
    match ICONS.lock().unwrap().get(token).cloned() {
        Some((bytes, ty)) => ([(axum::http::header::CONTENT_TYPE, ty)], bytes).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// 前端传来的封面（data URL 或纯 base64）：只收 PNG / JPG、不超过 1 MB，返回 (内容, 类型, 扩展名)
fn parse_icon(data: &str) -> Result<(Vec<u8>, &'static str, &'static str), String> {
    use base64::Engine;
    let b64 = data.split_once(";base64,").map(|(_, b)| b).unwrap_or(data);
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).map_err(|_| "封面图片数据不对".to_string())?;
    if bytes.len() > 1 << 20 {
        return Err("封面图片不能超过 1 MB".to_string());
    }
    match bytes.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => Ok((bytes, "image/png", "png")),
        [0xFF, 0xD8, 0xFF, ..] => Ok((bytes, "image/jpeg", "jpg")),
        _ => Err("封面只支持 PNG 或 JPG 图片".to_string()),
    }
}

/// `GET /pkg-serve/<令牌>.pkg`：给系统安装服务读文件（不走 Web 认证，令牌即凭证）。
pub async fn serve_pkg(Path(file): Path<String>, req: Request) -> Response {
    let token = file.strip_suffix(".pkg").unwrap_or(&file);
    let path = SERVED.lock().unwrap().get(token).cloned();
    let range = req.headers().get(axum::http::header::RANGE).and_then(|v| v.to_str().ok()).unwrap_or("-");
    tracing::info!("系统读取 pkg: {} range={} found={}", file, range, path.is_some());
    match path {
        // 默认每次读 64 KB：PS5 上小块读写很贵，改成 1 MB 一块。
        // M.2 上的 pkg 从原始挂载读：系统待机时也会继续安装，开着 /mnt/ext1 沙盒里的文件进待机会让主机唤醒卡死
        Some(p) => match tower_http::services::ServeFile::new(crate::common::storage::io_path(&p)).with_buf_chunk_size(1 << 20).try_call(req).await {
            Ok(r) => r.map(Body::new),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        },
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

// ---------------- 接口 ----------------

#[derive(Deserialize)]
pub struct InstallRequest {
    path: String,
    /// 主机下载队列卡片上显示的名称（不填用文件名）
    #[serde(default)]
    name: Option<String>,
    /// 卡片封面：PNG / JPG 的 data URL（不填用系统默认图）
    #[serde(default)]
    icon: Option<String>,
}

/// `POST /api/v1/pkg/install {path, name?, icon?}`：返回成功表示系统已接受，安装在主机后台进行。
pub async fn install_pkg(
    State(state): State<AppState>,
    axum::extract::Query(scope): axum::extract::Query<crate::server::handlers::local_files::Scope>,
    Json(req): Json<InstallRequest>,
) -> Json<ApiResponse<String>> {
    let port = state.config.read().await.server.port;
    let path = match crate::server::handlers::local_files::resolve(&state, &req.path, scope.all).await {
        Some(p) if p.is_file() => p,
        _ => return Json(ApiResponse::error(400, "文件不存在或不在下载目录内".to_string())),
    };
    let mut magic = [0u8; 4];
    let _ = std::fs::File::open(&path).and_then(|mut f| f.read_exact(&mut magic));
    // PS4 包是 CNT 容器（\x7FCNT），PS5 包是包着 CNT 的 FIH 外壳（\x7FFIH），同 ps5upload 两种都收。
    // 都不写 content ID，安装服务自己从包里读。
    if &magic != b"\x7FCNT" && &magic != b"\x7FFIH" {
        return Json(ApiResponse::error(400, "不是 PS 安装包（pkg）".to_string()));
    }

    let token = uuid::Uuid::new_v4().simple().to_string();
    // 先交本地路径（安装服务通过 /user 看 /data，系统直接读盘，payload 不用一直开着；BFpilot、
    // ps5upload 的先拷后装都这样）。被拒再走回环 http（同 ps5upload 的流式安装）。
    let local = path.to_str().filter(|p| p.starts_with("/data/")).map(|p| format!("/user{p}"));
    SERVED.lock().unwrap().insert(token.clone(), path.clone());
    let http = format!("http://127.0.0.1:{port}/pkg-serve/{token}.pkg");
    let file_name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = crate::common::clean_name(req.name.as_deref(), &file_name, 255);
    // 封面：存进 ICONS，经本机 http 交给系统（同 pkg 本身）
    let icon_url = match req.icon.as_deref().filter(|d| !d.is_empty()).map(parse_icon) {
        Some(Err(e)) => return Json(ApiResponse::error(400, e)),
        Some(Ok((bytes, ty, ext))) => {
            ICONS.lock().unwrap().insert(token.clone(), (bytes, ty));
            format!("http://127.0.0.1:{port}/pkg-icon/{token}.{ext}")
        }
        None => String::new(),
    };
    tracing::info!("安装 pkg: {} 名称「{}」封面 {} via {:?} / {}", path.display(), name, !icon_url.is_empty(), local, http);
    // 自定义名称 / 封面被系统当成参数错误（0x80A30003）拒绝时，去掉它们再装一次：卡片只是外观，不能害安装失败
    let custom = name != file_name || !icon_url.is_empty();
    let install = move |uri: &str| match install(uri, &name, &icon_url) {
        Err(0x80A30003) if custom => {
            tracing::warn!("自定义卡片被拒（0x80A30003），改用默认卡片重试");
            install(uri, &file_name, "")
        }
        r => r,
    };

    let call = tokio::task::spawn_blocking(move || {
        ready().map_err(Err)?;
        if let Some(uri) = local {
            match install(&uri) {
                Ok(id) => return Ok(id),
                Err(code) => tracing::warn!("本地路径安装被拒 0x{code:08X}，改用 http"),
            }
        }
        install(&http).map_err(Ok)
    });
    // 系统接口偶尔卡住不返回：60 秒还没结果就先告诉用户（线程只能留着）
    let result = match tokio::time::timeout(Duration::from_secs(60), call).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => Err(Err(e.to_string())),
        Err(_) => Err(Err("系统安装服务 60 秒没有响应，请看主机的通知；必要时重启主机".to_string())),
    };
    match result {
        Ok(content_id) => {
            tracing::info!("pkg 已交给系统安装: {} ({})", path.display(), content_id);
            let mut jobs = INSTALLS.lock().unwrap();
            jobs.insert(0, Install {
                id: token.clone(),
                name: path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                status: if content_id.is_empty() { "untracked" } else { "running" },
                content_id,
                stage: String::new(),
                done_bytes: 0,
                total_bytes: 0,
                error: None,
                unreadable: 0,
            });
            jobs.truncate(20);
            Json(ApiResponse::success("已开始安装，进度在主机的通知和下载队列里".to_string()))
        }
        Err(e) => {
            SERVED.lock().unwrap().remove(&token);
            ICONS.lock().unwrap().remove(&token);
            let msg = match e {
                Ok(code) => match hint(code) {
                    "" => format!("安装失败 0x{code:08X}"),
                    h => format!("安装失败 0x{code:08X}：{h}"),
                },
                Err(msg) => msg,
            };
            tracing::warn!("pkg 安装失败: {}: {}", path.display(), msg);
            Json(ApiResponse::error(500, msg))
        }
    }
}
