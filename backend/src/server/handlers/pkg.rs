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

#[link(name = "SceAppInstUtil")]
extern "C" {
    fn sceAppInstUtilInitialize() -> i32;
    fn sceAppInstUtilInstallByPackage(meta: *mut MetaInfo, pkg: *mut PkgInfo, playgo: *mut PlayGoInfo) -> i32;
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

fn install(uri: &str, name: &str) -> Result<(), u32> {
    // Sony 可能在返回后还读这些字符串：故意泄漏（每次安装几十字节）
    let leak = |s: &str| CString::new(s).unwrap_or_default().into_raw() as *const c_char;
    let empty = leak("");
    let mut meta = MetaInfo {
        uri: leak(uri),
        ex_uri: empty,
        playgo_scenario_id: empty,
        content_id: empty,
        content_name: leak(name),
        icon_url: empty,
        unknown_30: 0,
        reserved: [0; 7],
    };
    let mut pkg: PkgInfo = unsafe { std::mem::zeroed() };
    let mut playgo = Box::new(PlayGoInfo([0; std::mem::size_of::<PlayGoInfo>()]));
    match unsafe { sceAppInstUtilInstallByPackage(&mut meta, &mut pkg, &mut *playgo) } {
        0 => Ok(()),
        rc => Err(rc as u32),
    }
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

/// `GET /pkg-serve/<令牌>.pkg`：给系统安装服务读文件（不走 Web 认证，令牌即凭证）。
pub async fn serve_pkg(Path(file): Path<String>, req: Request) -> Response {
    let token = file.strip_suffix(".pkg").unwrap_or(&file);
    let path = SERVED.lock().unwrap().get(token).cloned();
    let range = req.headers().get(axum::http::header::RANGE).and_then(|v| v.to_str().ok()).unwrap_or("-");
    tracing::info!("系统读取 pkg: {} range={} found={}", file, range, path.is_some());
    match path {
        Some(p) => match tower_http::services::ServeFile::new(p).try_call(req).await {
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
}

/// `POST /api/v1/pkg/install {path}`：返回成功表示系统已接受，安装在主机后台进行。
pub async fn install_pkg(State(state): State<AppState>, Json(req): Json<InstallRequest>) -> Json<ApiResponse<String>> {
    let (download_dir, port) = {
        let c = state.config.read().await;
        (c.download.download_dir.clone(), c.server.port)
    };
    let download_dir = download_dir.canonicalize().unwrap_or(download_dir);
    let path = match PathBuf::from(&req.path).canonicalize() {
        Ok(p) if p.starts_with(&download_dir) && p.is_file() => p,
        _ => return Json(ApiResponse::error(400, "只能安装下载目录里的文件".to_string())),
    };
    let mut magic = [0u8; 4];
    let is_pkg = std::fs::File::open(&path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && &magic == b"\x7FCNT";
    if !is_pkg {
        return Json(ApiResponse::error(400, "不是 PS 安装包（pkg）".to_string()));
    }

    let token = uuid::Uuid::new_v4().simple().to_string();
    SERVED.lock().unwrap().insert(token.clone(), path.clone());
    let uri = format!("http://127.0.0.1:{port}/pkg-serve/{token}.pkg");
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    tracing::info!("安装 pkg: {} via {}", path.display(), uri);

    let call = tokio::task::spawn_blocking(move || ready().map_err(Err).and_then(|()| install(&uri, &name).map_err(Ok)));
    // 系统接口偶尔卡住不返回：60 秒还没结果就先告诉用户（线程只能留着）
    let result = match tokio::time::timeout(Duration::from_secs(60), call).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => Err(Err(e.to_string())),
        Err(_) => Err(Err("系统安装服务 60 秒没有响应，请看主机的通知；必要时重启主机".to_string())),
    };
    match result {
        Ok(()) => {
            tracing::info!("pkg 已交给系统安装: {}", path.display());
            Json(ApiResponse::success("已开始安装，进度在主机的通知和下载队列里".to_string()))
        }
        Err(e) => {
            SERVED.lock().unwrap().remove(&token);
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
