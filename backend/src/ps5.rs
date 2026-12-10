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

/// frontend/dist with every file gzipped (ps5/build.sh), served as Content-Encoding: gzip.
static FRONTEND: include_dir::Dir = include_dir::include_dir!("$CARGO_MANIFEST_DIR/../frontend/dist-gz");

/// Router fallback: the embedded web UI. Unknown paths get index.html, since the
/// Vue app does its own routing (same as ServeDir + not_found_service upstream).
pub async fn serve_frontend(uri: axum::http::Uri) -> axum::response::Response {
    use axum::response::IntoResponse;
    let path = uri.path().trim_start_matches('/');
    let (name, file) = match FRONTEND.get_file(format!("{path}.gz")) {
        Some(f) => (path, Some(f)),
        None => ("index.html", FRONTEND.get_file("index.html.gz")),
    };
    match file {
        Some(file) => {
            let mime = mime_guess::from_path(name).first_or_octet_stream();
            (
                [
                    (axum::http::header::CONTENT_TYPE, mime.to_string()),
                    (axum::http::header::CONTENT_ENCODING, "gzip".to_string()),
                ],
                file.contents(),
            )
                .into_response()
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

/// payload 版本号（ps5/build.sh 从 frontend/package.json 读）和编译时的提交号
pub const VERSION: &str = match option_env!("BAIDU_PS5_VERSION") { Some(v) => v, None => "dev" };
pub const BUILD: &str = match option_env!("BAIDU_PS5_BUILD") { Some(v) => v, None => "unknown" };

/// The kernel's classic notification pops up on the left of the screen (as ps5upload's do);
/// the JSON toast of sceNotificationSend only lands in the notification list.
fn toast(title: &str, body: &str) {
    let _ = ::ps5::notify::simple(&format!("{title}\n{body}"));
}

/// Runs first in main: moves into HOME and makes panics visible, since a
/// payload otherwise just vanishes.
pub fn init() {
    // Sent over the loader socket, a payload has no file name and shows up as
    // "payload.elf"; the process list shows the main thread's name, so set it.
    const SYS_THR_SET_NAME: libc::c_long = 464;
    unsafe { libc::syscall(SYS_THR_SET_NAME as _, -1 as libc::c_long, c"baidu-ps5.elf".as_ptr()) };
    keep_awake_while_transferring();
    watch_power();
    std::panic::set_hook(Box::new(|info| {
        let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        toast("baidu-ps5 崩溃了", &format!("{msg} @ {at}"));
    }));
    let _ = std::fs::create_dir_all(HOME);
    if let Err(e) = std::env::set_current_dir(HOME) {
        toast("baidu-ps5", &format!("无法进入 {HOME}: {e}"));
    }
    if !take_over() {
        toast("baidu-ps5", "已在运行的那份停不下来，这次启动退出");
        std::process::exit(0);
    }
    toast(&format!("baidu-ps5 v{VERSION}"), &format!("正在启动…（编译 {BUILD}）"));
}

/// One copy at a time, and the newest wins (as ps5upload does): resending the payload
/// is how people fix a stuck copy or upgrade. Two copies would share the database and
/// resume the same downloads. The running copy holds an flock on baidu-ps5.lock and keeps
/// its pid in it; a new copy asks it to stop with SIGTERM (main's graceful shutdown),
/// then SIGKILL. The kernel drops the lock when a process dies, so none goes stale.
fn take_over() -> bool {
    use std::io::{Read, Seek, Write};
    use std::os::fd::AsRawFd;
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(format!("{HOME}/baidu-ps5.lock"))
    else {
        return true; // no lock file possible: don't block startup over it
    };
    let fd = file.as_raw_fd();
    let locked = || unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } == 0;
    // Poll for the lock for up to `secs` seconds.
    let wait = |secs: u64| (0..secs * 5).any(|_| locked() || { std::thread::sleep(std::time::Duration::from_millis(200)); false });

    if !locked() {
        let mut text = String::new();
        let _ = file.read_to_string(&mut text);
        let old: libc::pid_t = text.trim().parse().unwrap_or(0);
        if old <= 0 || old == unsafe { libc::getpid() } {
            return false;
        }
        toast("baidu-ps5", &format!("正在替换已在运行的版本（pid {old}）…"));
        unsafe { libc::kill(old, libc::SIGTERM) };
        if !wait(15) {
            unsafe { libc::kill(old, libc::SIGKILL) };
            if !wait(5) {
                return false;
            }
        }
    }
    let _ = file.set_len(0);
    let _ = file.rewind();
    let _ = write!(file, "{}", unsafe { libc::getpid() });
    std::mem::forget(file); // hold the lock until this process exits
    true
}

/// The web server accepts connections from here on.
pub fn listening(port: u16) {
    let found = lan_ip();
    *ANNOUNCED.lock().unwrap() = found.clone();
    let ip = found.unwrap_or_else(|| "<PS5 IP>".into());
    toast(&format!("baidu-ps5 v{VERSION} 已启动"), &format!("在手机或电脑上打开 http://{ip}:{port}"));
}

static ANNOUNCED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// After a rebind: only speak up when there is an address the user hasn't been shown.
/// Waking from rest rebinds several times (clock jump, IP gone, IP back); same IP = silent.
fn relistening(port: u16) {
    let Some(ip) = lan_ip() else { return };
    if ANNOUNCED.lock().unwrap().as_deref() != Some(ip.as_str()) {
        listening(port);
    }
}

/// Startup returned an error: the payload is about to exit.
pub fn failed(e: &anyhow::Error) {
    toast("baidu-ps5 启动失败", &format!("{e:#}"));
}

// C/C++ code (SQLite, unrar) is built against the SDK headers, whose `struct stat`
// is FreeBSD 11's (120 bytes). ps5-std-rt replaces the global stat/fstat/lstat with
// FreeBSD 12 versions (224 bytes) for Rust's std, so ps5/stat11.h renames those calls
// in every C/C++ file to raw FreeBSD 11 system calls: ps5-std-rt has __ps5_stat11
// and __ps5_lstat11, these are the other two.
const SYS_FSTAT11: u64 = 189;
const SYS_FSTATAT11: u64 = 493;

extern "C" {
    fn __error() -> *mut core::ffi::c_int;
}

unsafe fn syscall4(n: u64, a: u64, b: u64, c: u64, d: u64) -> core::ffi::c_int {
    let ret: i64;
    let failed: u8;
    core::arch::asm!(
        "syscall",
        "setc {failed}",
        failed = out(reg_byte) failed,
        inlateout("rax") n as i64 => ret,
        in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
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

#[no_mangle]
pub unsafe extern "C" fn __ps5_fstat11(fd: core::ffi::c_int, buf: *mut core::ffi::c_void) -> core::ffi::c_int {
    syscall4(SYS_FSTAT11, fd as u64, buf as u64, 0, 0)
}

#[no_mangle]
pub unsafe extern "C" fn __ps5_fstatat11(
    fd: core::ffi::c_int,
    path: *const core::ffi::c_char,
    buf: *mut core::ffi::c_void,
    flag: core::ffi::c_int,
) -> core::ffi::c_int {
    syscall4(SYS_FSTATAT11, fd as u64, path as u64, buf as u64, flag as u64)
}

/// Shut down cleanly (from the web UI's 系统管理 → 停止运行).
pub fn stopped() {
    toast("baidu-ps5 已停止", "重新发送 payload 即可再次启动");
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

// While downloads or uploads run, tick the system power timer every 30 s, as input would
// (BDpan's keepAwake does the same); with no transfer the console sleeps on its own schedule.
// After the power button the console first sits in MAIN_ON_STANDBY (state 500, the payload
// still runs) for ~10 s, then suspends (300). While transferring we ask the system to keep it
// in 500 (sceSystemStateMgrRequestToKeepMainOnStandby, renewed every 5 s under two alternating
// names); needs "Stay connected to the Internet" in rest mode for the network to stay up.
#[link(name = "SceSystemService")]
extern "C" {
    fn sceSystemServicePowerTick() -> libc::c_int;
    /// 请求待机时让主处理器保持在 MAIN_ON_STANDBY，参数是请求的名字；请求会自己过期，要定时续
    fn sceSystemStateMgrRequestToKeepMainOnStandby(name: *const libc::c_char) -> libc::c_int;
    /// 返回当前电源状态（13.60 实测是返回值，不是写进 out）：0x3E8 WORKING、0x1F4 MAIN_ON_STANDBY、0x12C SUSPEND_ON_GOING
    fn sceSystemStateMgrGetCurrentState(out: *mut u32) -> libc::c_int;
}

/// 每 2 秒看一次电源状态，维护 POWER_QUIET：待机的那两种状态、或刚唤醒不到一分钟时为真，
/// 待机时不能继续的任务据此停下 / 等盘回来再恢复（见 common::storage::must_stop / ready）
fn watch_power() {
    use baidu_netdisk_rust::common::storage::POWER_QUIET;
    use std::time::{Duration, Instant, SystemTime};
    std::thread::spawn(|| {
        let (mut mono_prev, mut real_prev) = (Instant::now(), SystemTime::now());
        let mut woke: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let (mono, real) = (Instant::now(), SystemTime::now());
            if resumed(mono - mono_prev, real.duration_since(real_prev).unwrap_or_default()) {
                woke = Some(mono);
            }
            (mono_prev, real_prev) = (mono, real);
            let mut st = [0u32; 16];
            let state = unsafe { sceSystemStateMgrGetCurrentState(st.as_mut_ptr()) } as u32;
            let standby = matches!(state, 0x1F4 | 0x12C);
            let waking = woke.is_some_and(|w| w.elapsed() < Duration::from_secs(60));
            POWER_QUIET.store(standby || waking, std::sync::atomic::Ordering::Relaxed);
        }
    });
}

// Sony's malloc keeps freed memory and has no trim for the main heap: after a download
// ~5 MB of freed buffers stayed with the process for good. Large blocks therefore come
// straight from mmap and go back with munmap; small ones still use malloc.
struct ReturningAlloc;

const BIG: usize = 256 * 1024;
const PAGE: usize = 4096;

fn is_big(l: std::alloc::Layout) -> bool {
    l.size() >= BIG && l.align() <= PAGE
}

unsafe impl std::alloc::GlobalAlloc for ReturningAlloc {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        if !is_big(l) {
            return std::alloc::System.alloc(l);
        }
        let p = libc::mmap(
            std::ptr::null_mut(),
            l.size(),
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANON,
            -1,
            0,
        );
        if p == libc::MAP_FAILED { std::ptr::null_mut() } else { p.cast() }
    }

    unsafe fn alloc_zeroed(&self, l: std::alloc::Layout) -> *mut u8 {
        if is_big(l) { self.alloc(l) } else { std::alloc::System.alloc_zeroed(l) } // mmap pages are zeroed
    }

    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        if is_big(l) {
            libc::munmap(p.cast(), l.size());
        } else {
            std::alloc::System.dealloc(p, l)
        }
    }

    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, new_size: usize) -> *mut u8 {
        let new = std::alloc::Layout::from_size_align_unchecked(new_size, l.align());
        if !is_big(l) && !is_big(new) {
            return std::alloc::System.realloc(p, l, new_size);
        }
        if is_big(l) && is_big(new) && l.size().div_ceil(PAGE) == new_size.div_ceil(PAGE) {
            return p; // same pages
        }
        let q = self.alloc(new);
        if !q.is_null() {
            std::ptr::copy_nonoverlapping(p, q, l.size().min(new_size));
            self.dealloc(p, l);
        }
        q
    }
}

#[global_allocator]
static ALLOC: ReturningAlloc = ReturningAlloc;

fn keep_awake_while_transferring() {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    // 两个名字轮换：续一个请求时另一个仍然有效，中间不会断档
    const NAMES: [&std::ffi::CStr; 2] = [c"baidu-ps5 A", c"baidu-ps5 B"];
    use baidu_netdisk_rust::common::storage::NO_STANDBY_ROUNDS;
    use baidu_netdisk_rust::downloader::scheduler::TRANSFER_ROUNDS;
    let rounds = &TRANSFER_ROUNDS;
    std::thread::spawn(move || {
        let mut last = rounds.load(Ordering::Relaxed);
        let mut last_change = Instant::now() - Duration::from_secs(3600);
        let mut last_ext = NO_STANDBY_ROUNDS.load(Ordering::Relaxed);
        let mut last_ext_change = Instant::now() - Duration::from_secs(3600);
        let mut last_tick = Instant::now() - Duration::from_secs(3600);
        let mut last_keep = Instant::now() - Duration::from_secs(3600);
        let mut next_name = 0;
        let mut last_ret = None;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let now = rounds.load(Ordering::Relaxed);
            if now != last {
                last = now;
                last_change = Instant::now();
            }
            let ext = NO_STANDBY_ROUNDS.load(Ordering::Relaxed);
            if ext != last_ext {
                last_ext = ext;
                last_ext_change = Instant::now();
            }
            // 30 秒内有过传输进度就算在传输
            let busy = last_change.elapsed() < Duration::from_secs(30);
            // 30 秒内读写过待机时不能继续的盘（见 common::storage::standby_ok）：不请求待机保持，
            // 让主机照常睡下（这些任务已在待机前停下，唤醒后接着传）
            let external = last_ext_change.elapsed() < Duration::from_secs(30);
            if busy {
                if last_tick.elapsed() >= Duration::from_secs(30) {
                    last_tick = Instant::now();
                    unsafe { sceSystemServicePowerTick() }; // 阻止自动待机
                }
            }
            // 待机休眠模式：永不休眠 = 一直续请求；自动 = 有任务时续；两种都不为待机时不能继续的盘（见 common::storage::standby_ok）续。不再续后请求自己过期，主机照常睡下
            let keep = match baidu_netdisk_rust::downloader::scheduler::STANDBY_MODE.load(Ordering::Relaxed) {
                2 => !external,
                1 => busy && !external,
                _ => false,
            };
            if last_keep.elapsed() >= Duration::from_secs(5) && keep {
                last_keep = Instant::now();
                let ret = unsafe { sceSystemStateMgrRequestToKeepMainOnStandby(NAMES[next_name].as_ptr()) };
                next_name ^= 1;
                if last_ret != Some(ret) {
                    // 0 = 成功；0xffffffb2 = 这个固件没有这个功能
                    tracing::info!("待机休眠模式: RequestToKeepMainOnStandby=0x{:08x}", ret as u32);
                    last_ret = Some(ret);
                }
            }
        }
    });
}

// The listening socket can die under a running payload: after rest mode or a Wi-Fi drop every
// accept() fails (os error 163) while a fresh socket works. Same idea as ps5upload's web UI,
// three triggers for binding a new listener:
// - every 5 s, a clock gap (the console slept) or a change in the console's IPv4 addresses
//   (Wi-Fi reconnect, DHCP, another network): rebind at once, before anything fails;
// - accept() failing for 5 s in a row (WatchedListener): covers what the first two miss.
pub async fn serve_rebinding(
    mut listener: tokio::net::TcpListener,
    addr: String,
    port: u16,
    app: axum::Router,
    config: std::sync::Arc<tokio::sync::RwLock<baidu_netdisk_rust::config::AppConfig>>,
) -> std::io::Result<()> {
    use axum::serve::ListenerExt;
    loop {
        let broken = std::sync::Arc::new(tokio::sync::Notify::new());
        // tap_io: axum gives ConnectInfo<SocketAddr> for any TapIo-wrapped listener
        let watched = WatchedListener { inner: listener, broken: broken.clone(), err_since: None }.tap_io(|_| {});
        let serve = std::future::IntoFuture::into_future(axum::serve(
            watched,
            app.clone().into_make_service_with_connect_info::<std::net::SocketAddr>(),
        ));
        let reason = tokio::select! {
            result = serve => return result,
            r = listener_stale(&config) => r,
            _ = broken.notified() => "监听端口持续报错 5 秒",
        };
        tracing::warn!("{}，重新绑定监听端口: {}", reason, addr);
        listener = loop {
            match tokio::net::TcpListener::bind(&addr).await {
                Ok(l) => break l,
                Err(e) => {
                    tracing::warn!("重新绑定 {} 失败: {}，2 秒后重试", addr, e);
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
            }
        };
        relistening(port);
    }
}

/// The TCP listener, plus: accept() failing for BROKEN in a row wakes `broken` (the rebind).
/// Out of descriptors or buffers only backs off: the listener is fine, a rebind would not help.
struct WatchedListener {
    inner: tokio::net::TcpListener,
    broken: std::sync::Arc<tokio::sync::Notify>,
    err_since: Option<std::time::Instant>,
}

const BROKEN: std::time::Duration = std::time::Duration::from_secs(5);

impl axum::serve::Listener for WatchedListener {
    type Io = tokio::net::TcpStream;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        use std::io::ErrorKind::*;
        loop {
            let e = match self.inner.accept().await {
                Ok(conn) => {
                    self.err_since = None;
                    return conn;
                }
                Err(e) => e,
            };
            // One client gave up mid-handshake: nothing wrong with the listener
            if matches!(e.kind(), ConnectionRefused | ConnectionAborted | ConnectionReset) {
                continue;
            }
            let busy = matches!(e.raw_os_error(), Some(libc::EMFILE | libc::ENFILE | libc::ENOBUFS | libc::ENOMEM));
            if !busy {
                let since = *self.err_since.get_or_insert_with(std::time::Instant::now);
                if since.elapsed() >= BROKEN {
                    tracing::warn!("accept 持续失败: {}", e);
                    self.broken.notify_one();
                    // serve_rebinding drops this listener now; never hand out another connection
                    return std::future::pending().await;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

const WATCH: std::time::Duration = std::time::Duration::from_secs(5);
/// A gap this much longer than WATCH between two checks means the console slept.
const RESUME_GAP: std::time::Duration = std::time::Duration::from_secs(10);

/// True after a sleep: the monotonic clock jumped (the task was frozen), or the wall clock ran
/// far ahead of the monotonic one (a monotonic clock that stops in rest mode). A clock set by
/// hand looks the same: one harmless rebind.
fn resumed(mono: std::time::Duration, real: std::time::Duration) -> bool {
    mono > WATCH + RESUME_GAP || real > mono + RESUME_GAP
}

/// Returns why the listener should be rebound. Also passes the standby-mode setting on to
/// the keep-awake thread each round (at most 5 s late).
async fn listener_stale(config: &tokio::sync::RwLock<baidu_netdisk_rust::config::AppConfig>) -> &'static str {
    use baidu_netdisk_rust::config::StandbyMode;
    let mut mono_prev = std::time::Instant::now();
    let mut real_prev = std::time::SystemTime::now();
    let mut addrs_prev = own_ipv4_addrs();
    loop {
        tokio::time::sleep(WATCH).await;
        let keep = config.read().await.server.standby_mode;
        let mode = match keep { StandbyMode::Off => 0, StandbyMode::Auto => 1, StandbyMode::Never => 2 };
        baidu_netdisk_rust::downloader::scheduler::STANDBY_MODE.store(mode, std::sync::atomic::Ordering::Relaxed);

        let (mono, real) = (std::time::Instant::now(), std::time::SystemTime::now());
        let gap = resumed(mono - mono_prev, real.duration_since(real_prev).unwrap_or_default());
        (mono_prev, real_prev) = (mono, real);
        if gap {
            return "待机唤醒（时钟跳变）";
        }
        // None = getifaddrs failed this round: keep the last list, never rebind on it.
        if let Some(addrs) = own_ipv4_addrs() {
            if addrs_prev.as_ref().is_some_and(|p| *p != addrs) {
                return "主机 IP 地址变化（网络重连）";
            }
            addrs_prev = Some(addrs);
        }
    }
}

/// The console's IPv4 addresses (loopback left out), sorted.
fn own_ipv4_addrs() -> Option<Vec<std::net::Ipv4Addr>> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut p = head;
    while !p.is_null() {
        let ifa = unsafe { &*p };
        if !ifa.ifa_addr.is_null() && unsafe { (*ifa.ifa_addr).sa_family } as i32 == libc::AF_INET {
            let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
            let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
            if !ip.is_loopback() {
                out.push(ip);
            }
        }
        p = ifa.ifa_next;
    }
    unsafe { libc::freeifaddrs(head) };
    out.sort();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::resumed;
    use std::time::Duration;
    const S: fn(u64) -> Duration = Duration::from_millis;
    #[test]
    fn clock_gap_means_resume() {
        assert!(!resumed(S(5000), S(5000)));
        assert!(!resumed(S(5300), S(5200))); // jitter
        assert!(resumed(S(30000), S(30000))); // the task was frozen
        assert!(resumed(S(5000), S(3_600_000))); // monotonic stopped in rest mode
        assert!(!resumed(S(5000), S(0))); // wall clock set back: no underflow
    }
}
