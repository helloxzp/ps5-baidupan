//! PS5 payload glue (built with `--features ps5`, see ps5/build.sh).

use ps5_std_rt as _; // keeps the FreeBSD-std glue linked

// std's Backtrace references these two libunwind calls, which the SDK lacks.
// Capture only runs with RUST_BACKTRACE set, which never happens on the console.
#[no_mangle]
pub extern "C" fn _Unwind_GetCFA(_ctx: *mut core::ffi::c_void) -> usize {
    0
}

#[no_mangle]
pub extern "C" fn _Unwind_FindEnclosingFunction(pc: *mut core::ffi::c_void) -> *mut core::ffi::c_void {
    pc
}

static FRONTEND: include_dir::Dir = include_dir::include_dir!("$CARGO_MANIFEST_DIR/../frontend/dist");

/// Router fallback: the embedded web UI. Unknown paths get index.html, since the
/// Vue app does its own routing (same as ServeDir + not_found_service upstream).
pub async fn serve_frontend(uri: axum::http::Uri) -> axum::response::Response {
    use axum::response::IntoResponse;
    let path = uri.path().trim_start_matches('/');
    let file = FRONTEND.get_file(path).or_else(|| FRONTEND.get_file("index.html"));
    match file {
        Some(file) => {
            let mime = mime_guess::from_path(file.path()).first_or_octet_stream();
            ([(axum::http::header::CONTENT_TYPE, mime.to_string())], file.contents()).into_response()
        }
        None => axum::http::StatusCode::NOT_FOUND.into_response(),
    }
}

/// The console's LAN address: connecting a UDP socket only picks the outgoing
/// interface, nothing is sent.
fn lan_ip() -> Option<String> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:53").ok()?;
    Some(socket.local_addr().ok()?.ip().to_string())
}

/// Everything relative (config/, downloads/, logs/, frontend/dist) lives here.
pub const HOME: &str = "/data/baidu-ps5";

fn toast(title: &str, body: &str) {
    let _ = ::ps5::Toast::new(title).sub(body).send();
}

/// Runs first in main: moves into HOME and makes panics visible, since a
/// payload otherwise just vanishes.
pub fn init() {
    keep_awake_while_transferring();
    std::panic::set_hook(Box::new(|info| {
        let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        toast("baidu-ps5 crashed", &format!("{msg} @ {at}"));
    }));
    sqlite_use_stat11();
    let _ = std::fs::create_dir_all(HOME);
    if let Err(e) = std::env::set_current_dir(HOME) {
        toast("baidu-ps5", &format!("cannot enter {HOME}: {e}"));
    }
    toast("baidu-ps5", "starting...");
}

/// The web server accepts connections from here on.
pub fn listening(port: u16) {
    let ip = lan_ip().unwrap_or_else(|| "<PS5 IP>".into());
    toast("baidu-ps5 ready", &format!("open http://{ip}:{port} on your phone or PC"));
}

/// Startup returned an error: the payload is about to exit.
pub fn failed(e: &anyhow::Error) {
    toast("baidu-ps5 failed", &format!("{e:#}"));
}

// SQLite is C built against the SDK headers, whose `struct stat` is FreeBSD 11's
// (120 bytes). ps5-std-rt replaces the global stat/fstat/lstat with FreeBSD 12
// versions (224 bytes) for Rust's std, so SQLite's calls overran its buffers.
// Its unix VFS lets us swap those syscalls by name for raw FreeBSD 11 ones.
const SYS_STAT11: i64 = 188;
const SYS_FSTAT11: i64 = 189;
const SYS_LSTAT11: i64 = 190;

extern "C" {
    fn __error() -> *mut core::ffi::c_int;
}

unsafe fn syscall2(n: i64, a: u64, b: u64) -> core::ffi::c_int {
    let ret: i64;
    let failed: u8;
    core::arch::asm!(
        "syscall",
        "setc {failed}",
        failed = out(reg_byte) failed,
        inlateout("rax") n => ret,
        in("rdi") a, in("rsi") b,
        lateout("rcx") _, lateout("r11") _,
        options(nostack),
    );
    if failed != 0 {
        *__error() = ret as core::ffi::c_int;
        -1
    } else {
        ret as core::ffi::c_int
    }
}

unsafe extern "C" fn stat11(path: *const core::ffi::c_char, buf: *mut core::ffi::c_void) -> core::ffi::c_int {
    syscall2(SYS_STAT11, path as u64, buf as u64)
}
unsafe extern "C" fn fstat11(fd: core::ffi::c_int, buf: *mut core::ffi::c_void) -> core::ffi::c_int {
    syscall2(SYS_FSTAT11, fd as u64, buf as u64)
}
unsafe extern "C" fn lstat11(path: *const core::ffi::c_char, buf: *mut core::ffi::c_void) -> core::ffi::c_int {
    syscall2(SYS_LSTAT11, path as u64, buf as u64)
}

fn sqlite_use_stat11() {
    use rusqlite::ffi;
    unsafe {
        let vfs = ffi::sqlite3_vfs_find(std::ptr::null());
        let Some(set) = vfs.as_ref().and_then(|v| v.xSetSystemCall) else {
            return toast("baidu-ps5", "SQLite has no unix VFS to patch");
        };
        let calls: [(&core::ffi::CStr, *const ()); 3] = [
            (c"stat", stat11 as *const ()),
            (c"fstat", fstat11 as *const ()),
            (c"lstat", lstat11 as *const ()),
        ];
        for (name, f) in calls {
            let ptr: ffi::sqlite3_syscall_ptr = Some(core::mem::transmute::<*const (), unsafe extern "C" fn()>(f));
            if set(vfs, name.as_ptr(), ptr) != ffi::SQLITE_OK {
                toast("baidu-ps5", &format!("SQLite refused to swap {name:?}"));
            }
        }
    }
}

/// Shut down cleanly (from the web UI's 系统管理 → 停止运行).
pub fn stopped() {
    toast("baidu-ps5 stopped", "send the payload again to restart");
}

// TCP receive window. The console's default receive buffer is 64 KB, which caps
// each connection far below the line (per-connection speed is roughly buffer / RTT).
// Measured on a PS5: the kernel refuses 8 MB, accepts 4 MB and 2 MB, and clamps
// every accepted size to 512 KB. 4 MB is the largest size it accepts (ps5upload
// asks for the same), so a firmware that lifts the clamp gets the most room.
// reqwest has no knob for it, so ps5/build.sh links with --wrap=connect and every
// connect() goes through here first: the buffer must be set before the handshake
// for the window scale to be negotiated.
const RCVBUF_BYTES: libc::c_int = 4 * 1024 * 1024;

extern "C" {
    fn __real_connect(fd: libc::c_int, addr: *const libc::sockaddr, len: libc::socklen_t) -> libc::c_int;
}

#[no_mangle]
pub unsafe extern "C" fn __wrap_connect(
    fd: libc::c_int,
    addr: *const libc::sockaddr,
    len: libc::socklen_t,
) -> libc::c_int {
    // A refusal keeps the default buffer; the connection itself must not fail over it.
    let _ = libc::setsockopt(
        fd,
        libc::SOL_SOCKET,
        libc::SO_RCVBUF,
        &RCVBUF_BYTES as *const libc::c_int as *const libc::c_void,
        core::mem::size_of::<libc::c_int>() as libc::socklen_t,
    );
    __real_connect(fd, addr, len)
}

// Rest mode freezes or kills the payload. While downloads or uploads run, tick the system
// power timer every 30 s, as input would (BDpan's keepAwake does the same); with
// no transfer the console sleeps on its own schedule.
#[link(name = "SceSystemService")]
extern "C" {
    fn sceSystemServicePowerTick() -> libc::c_int;
}

fn keep_awake_while_transferring() {
    use std::sync::atomic::Ordering;
    let rounds = &baidu_netdisk_rust::downloader::scheduler::TRANSFER_ROUNDS;
    std::thread::spawn(move || {
        let mut last = rounds.load(Ordering::Relaxed);
        let mut reported = false;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(30));
            let now = rounds.load(Ordering::Relaxed);
            if now == last {
                continue;
            }
            last = now;
            let result = unsafe { sceSystemServicePowerTick() };
            if !reported {
                reported = true;
                tracing::info!("传输中，阻止自动待机: sceSystemServicePowerTick=0x{:08x}", result as u32);
            }
        }
    });
}

// The listening socket can die under a running payload: after rest mode, and also
// after a Wi-Fi drop without any sleep, every accept() fails with os error 163 and
// axum::serve retries it forever. Fresh sockets work, so the server asks itself for
// /health every `server.listener_check_secs` (default 5, 0 = off) and binds a new
// listener when it gets no answer
// (ps5upload's web UI rebinds too, on a clock gap only, which misses the Wi-Fi case).
pub async fn serve_rebinding(
    mut listener: tokio::net::TcpListener,
    addr: String,
    port: u16,
    app: axum::Router,
    config: std::sync::Arc<tokio::sync::RwLock<baidu_netdisk_rust::config::AppConfig>>,
) -> std::io::Result<()> {
    loop {
        let serve = std::future::IntoFuture::into_future(axum::serve(
            listener,
            app.clone().into_make_service_with_connect_info::<std::net::SocketAddr>(),
        ));
        tokio::select! {
            result = serve => return result,
            _ = listener_dead(&addr, &config) => {}
        }
        tracing::warn!("监听 socket 失效（待机唤醒或网络重连），重新绑定: {}", addr);
        listener = loop {
            match tokio::net::TcpListener::bind(&addr).await {
                Ok(l) => break l,
                Err(e) => {
                    tracing::warn!("重新绑定 {} 失败: {}，2 秒后重试", addr, e);
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
            }
        };
        listening(port);
    }
}

/// Returns after two health checks in a row get no HTTP answer from our own server.
/// The interval is read from the config each round, so a change in the settings
/// page takes effect without a restart.
async fn listener_dead(
    addr: &str,
    config: &tokio::sync::RwLock<baidu_netdisk_rust::config::AppConfig>,
) {
    use std::time::Duration;
    let mut target: std::net::SocketAddr = match addr.parse() {
        Ok(a) => a,
        // An address we cannot parse (a host name): no check, never rebind.
        Err(_) => return std::future::pending().await,
    };
    if target.ip().is_unspecified() {
        target.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
    }
    let mut failures = 0;
    loop {
        let secs = config.read().await.server.listener_check_secs;
        if secs == 0 {
            failures = 0;
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        }
        tokio::time::sleep(Duration::from_secs(secs)).await;
        let ok = tokio::time::timeout(Duration::from_secs(3), health_answers(target))
            .await
            .unwrap_or(false);
        failures = if ok { 0 } else { failures + 1 };
        if failures >= 2 {
            return;
        }
    }
}

async fn health_answers(target: std::net::SocketAddr) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Ok(mut s) = tokio::net::TcpStream::connect(target).await else {
        return false;
    };
    let req = b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    let mut buf = [0u8; 12];
    s.write_all(req).await.is_ok() && matches!(s.read(&mut buf).await, Ok(n) if n > 0)
}
