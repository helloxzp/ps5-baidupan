//! 公共模块
//!
//! 提供跨模块使用的通用组件

pub mod atomic_write;
pub mod dns_cache;
mod memory_monitor;
pub mod path_utils;
pub mod proxy;
pub mod proxy_fallback;
pub mod reclaim_tracker;
mod refresh_coordinator;
pub mod retry;
mod speed_anomaly_detector;
mod thread_stagnation_detector;

pub use atomic_write::{cleanup_stale_tmp_files, write_atomic, write_atomic_sync};
pub use memory_monitor::{MemoryAnomaly, MemoryMonitor, MemoryMonitorConfig, MemorySample};
pub use path_utils::generate_unique_path;
pub use proxy::{ProxyConfig, ProxyType};
pub use proxy_fallback::{
    is_proxy_or_connection_error, perform_proxy_hot_update, probe_proxy, start_proxy_probe_task,
    ProxyFallbackManager, ProxyHotUpdater, ProxyRuntimeStatus,
};
pub use refresh_coordinator::{RefreshCoordinator, RefreshCoordinatorConfig, RefreshGuard};
pub use speed_anomaly_detector::{SpeedAnomalyConfig, SpeedAnomalyDetector};
pub use thread_stagnation_detector::{StagnationConfig, ThreadStagnationDetector};

/// 系统报的英文错误（如 "No space left on device (os error 28)"）换成中文给页面看；
/// 代码里自己写的中文错误原样返回，认不出的保留原文
pub fn zh_err(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    if e.raw_os_error().is_none() && e.get_ref().is_some() {
        return e.to_string(); // 自己 new 出来的，带着中文说明
    }
    let s = match e.kind() {
        NotFound => "文件或文件夹不存在",
        PermissionDenied => "没有权限",
        AlreadyExists => "已存在同名文件",
        StorageFull => "磁盘空间不足",
        ReadOnlyFilesystem => "磁盘是只读的",
        DirectoryNotEmpty => "文件夹不是空的",
        CrossesDevices => "不能跨磁盘移动",
        InvalidFilename => "文件名不合法或太长",
        ResourceBusy => "文件正在被使用",
        UnexpectedEof => "文件不完整（被截断了）",
        TimedOut => "超时",
        Interrupted => "已取消",
        _ if e.raw_os_error() == Some(libc::EIO) => "磁盘读写出错",
        _ => return e.to_string(),
    };
    s.to_string()
}

/// 存储路径和待机的统一处理。
///
/// 路径有两种，任意路径都可以传进来，需要换的才换，其余原样返回：
/// - io_path：真正打开读写用的路径；
/// - view_path：给前端显示、做下载目录检查用的路径。
///
/// 目前要换的只有外接 M.2 扩展存储，它是两层挂载：/mnt/original_m2 是原始挂载，/mnt/ext1 是叠在上面的
/// 沙盒视图，物理同一批文件。待机时系统只卸沙盒、原始挂载一直在；攥着沙盒里的文件进待机会让 M.2
/// 非正常断开、唤醒卡死（12-10 分析 + 实测）。所以读写走 /mnt/original_m2，显示和检查用 /mnt/ext1。
///
/// 用法约定：
/// - 读写一律用 io_path。下载任务在创建和恢复时就存成读写路径（下载引擎里上百处直接拿它读写）；
///   其余（上传、解压、文件操作、pkg 安装、本地文件下载）存显示路径，在打开文件处换。
/// - 给用户看的一律用 view_path：下载任务的路径序列化时换（serialize_view），事件里换；
///   本地文件接口的入口 resolve() 先换成显示路径再检查是否在下载目录内。
/// - 待机：standby_ok 判断能不能继续（内置盘、M.2 能；USB 不能），must_stop 判断现在要不要停，
///   ready 判断唤醒后能不能恢复，note_io 记"不能继续的盘"的活动（有活动就不请求待机保持）。
///   12-10 实测 M.2 上下载待机 12 分半照常全速下了约 30 GB。
pub mod storage {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    const M2_VIEW: &str = "/mnt/ext1";
    const M2_PHYSICAL: &str = "/mnt/original_m2";

    /// 打开读写用的路径。目前：/mnt/ext1/... → /mnt/original_m2/...（原始挂载存在时；非 PS5 原样）
    pub fn io_path(path: &Path) -> PathBuf {
        swap_prefix(path, M2_VIEW, M2_PHYSICAL, Path::new(M2_PHYSICAL).is_dir())
    }

    /// 显示和下载目录检查用的路径。目前：/mnt/original_m2/... → /mnt/ext1/...
    pub fn view_path(path: &Path) -> PathBuf {
        swap_prefix(path, M2_PHYSICAL, M2_VIEW, true)
    }

    /// 主机正往待机走（电源状态是待机的那两种，或刚唤醒不到一分钟）。ps5.rs 的电源状态线程维护
    pub static POWER_QUIET: AtomicBool = AtomicBool::new(false);

    /// 读写"待机时不能继续"的盘的次数，只增不减（note_io 记）。ps5.rs 的待机保持线程看它：
    /// 30 秒内有这种活动就不请求待机保持，让主机照常睡下（这些任务已在待机前停下）
    pub static NO_STANDBY_ROUNDS: AtomicU64 = AtomicU64::new(0);

    /// 待机时能不能继续读写 `path`。显示路径、读写路径都可以传（内部先换成 io_path）。
    /// 前提：凡是读写都经过 io_path——下载任务创建 / 恢复时就存成读写路径，其余在打开文件处换。
    /// 能：内置盘、M.2 原始挂载 /mnt/original_m2；不能：USB 盘 /mnt/usbN、/mnt/extN 沙盒视图
    /// （待机会断电或被卸，开着它们上面的文件进待机会让主机唤醒卡死）。
    /// 能继续的按内置盘处理：请求待机保持、待机不停；不能的在待机前停下、关文件，唤醒后恢复或提示重做。
    pub fn standby_ok(path: &Path) -> bool {
        raw_standby_ok(&io_path(path))
    }

    fn raw_standby_ok(path: &Path) -> bool {
        !path.to_str().is_some_and(|s| s.starts_with("/mnt/usb") || s.starts_with("/mnt/ext"))
    }

    /// 主机正往待机走，读写 `path` 的任务现在必须停下、关掉文件
    pub fn must_stop(path: &Path) -> bool {
        !standby_ok(path) && POWER_QUIET.load(Ordering::Relaxed)
    }

    /// 唤醒后能恢复了吗：主机醒着，`path` 所在的盘已经重新挂上能读（外接盘唤醒后要过一会儿才回来）
    pub fn ready(path: &Path) -> bool {
        if POWER_QUIET.load(Ordering::Relaxed) {
            return false;
        }
        let root: PathBuf = io_path(path).components().take(3).collect(); // 例如 /mnt/usb0
        std::fs::read_dir(root).is_ok()
    }

    /// 读写 `path` 时调用：待机时不能继续的盘就记一次（见 NO_STANDBY_ROUNDS）
    pub fn note_io(path: &Path) {
        if !standby_ok(path) {
            NO_STANDBY_ROUNDS.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// serde serialize_with：任务路径返回给前端时统一显示 /mnt/ext1（任务结构体只用于接口，不用于持久化）
    pub fn serialize_view<S: serde::Serializer>(path: &Path, s: S) -> Result<S::Ok, S::Error> {
        serde::Serialize::serialize(&view_path(path), s)
    }

    fn swap_prefix(path: &Path, from: &str, to: &str, enabled: bool) -> PathBuf {
        match path.strip_prefix(from) {
            Ok(rest) if enabled && rest.as_os_str().is_empty() => PathBuf::from(to),
            Ok(rest) if enabled => Path::new(to).join(rest),
            _ => path.to_path_buf(),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn m2_prefix_swap() {
            let (v, p) = (M2_VIEW, M2_PHYSICAL);
            // 原始挂载不存在（非 PS5）：原样
            assert_eq!(swap_prefix(Path::new("/mnt/ext1/download/a.bin"), v, p, false), PathBuf::from("/mnt/ext1/download/a.bin"));
            // 存在：只改 /mnt/ext1 开头的，/mnt/ext10、USB、内置盘不动
            assert_eq!(swap_prefix(Path::new("/mnt/ext1/download/a.bin"), v, p, true), PathBuf::from("/mnt/original_m2/download/a.bin"));
            assert_eq!(swap_prefix(Path::new("/mnt/ext1"), v, p, true), PathBuf::from("/mnt/original_m2"));
            assert_eq!(swap_prefix(Path::new("/mnt/ext10/x"), v, p, true), PathBuf::from("/mnt/ext10/x"));
            assert_eq!(swap_prefix(Path::new("/mnt/usb0/y"), v, p, true), PathBuf::from("/mnt/usb0/y"));
            assert_eq!(swap_prefix(Path::new("/data/x"), v, p, true), PathBuf::from("/data/x"));
            // 反向
            assert_eq!(view_path(Path::new("/mnt/original_m2/download/a.bin")), PathBuf::from("/mnt/ext1/download/a.bin"));
            assert_eq!(view_path(Path::new("/mnt/ext1/download/a.bin")), PathBuf::from("/mnt/ext1/download/a.bin"));
            // 规则本身：原始挂载、内置盘能继续；USB、沙盒视图不能
            assert!(raw_standby_ok(Path::new("/mnt/original_m2/download/a.bin")));
            assert!(raw_standby_ok(Path::new("/data/x")));
            assert!(!raw_standby_ok(Path::new("/mnt/usb0/y")));
            assert!(!raw_standby_ok(Path::new("/mnt/ext1/download/a.bin")));
        }

        #[test]
        fn serialize_shows_view_path() {
            #[derive(serde::Serialize)]
            struct T {
                #[serde(serialize_with = "serialize_view")]
                p: PathBuf,
            }
            let j = serde_json::to_string(&T { p: "/mnt/original_m2/download/x".into() }).unwrap();
            assert_eq!(j, r#"{"p":"/mnt/ext1/download/x"}"#);
            let j = serde_json::to_string(&T { p: "/data/x".into() }).unwrap();
            assert_eq!(j, r#"{"p":"/data/x"}"#);
        }
    }
}

/// 用户填的名称：去掉控制字符和首尾空白，最多 `max_bytes` 字节（按字符截断）；空了用 `fallback`
pub fn clean_name(custom: Option<&str>, fallback: &str, max_bytes: usize) -> String {
    let mut name: String = custom.unwrap_or("").chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string();
    while name.len() > max_bytes {
        name.pop();
    }
    if name.is_empty() { fallback.to_string() } else { name }
}

#[cfg(test)]
mod clean_name_tests {
    use super::clean_name;

    #[test]
    fn custom_or_fallback() {
        assert_eq!(clean_name(Some("  我的游戏 "), "file", 255), "我的游戏");
        assert_eq!(clean_name(Some("a\nb\tc"), "file", 255), "abc");
        assert_eq!(clean_name(Some("   "), "file", 255), "file");
        assert_eq!(clean_name(None, "file", 255), "file");
        let n = clean_name(Some(&"游".repeat(100)), "file", 255); // 300 字节
        assert!(n.len() <= 255 && n.chars().all(|c| c == '游'));
    }
}

#[cfg(test)]
mod zh_err_tests {
    use super::zh_err;
    use std::io::{Error, ErrorKind};

    #[test]
    fn translates_system_errors_keeps_custom_text() {
        assert_eq!(zh_err(&Error::from_raw_os_error(libc::ENOSPC)), "磁盘空间不足");
        assert_eq!(zh_err(&Error::from_raw_os_error(libc::ENOENT)), "文件或文件夹不存在");
        assert_eq!(zh_err(&Error::new(ErrorKind::InvalidData, "文件头损坏")), "文件头损坏");
    }
}

/// 内置硬盘（/data、/user）上的新文件先让 BFS 真正占好空间：PS5 实测写 4 GB 从 205 提到 240 MB/s，
/// ftruncate 只改大小、和不预分配一样快。只占到 64 KB 整数倍；之后文件大小可能就是占的长度，
/// 调用方要自己 set_len 到准确大小。其他盘、调用失败都什么也不做。
pub fn bfs_reserve(file: &std::fs::File, path: &std::path::Path, size: u64) {
    #[cfg(feature = "ps5")]
    {
        #[link(name = "SceFsInternalForVsh")]
        extern "C" {
            fn sceFsBfsExtendFile(fd: std::ffi::c_int, length: i64) -> std::ffi::c_int;
        }
        let len = size - size % (64 << 10);
        if len > 0 && (path.starts_with("/data") || path.starts_with("/user")) {
            use std::os::fd::AsRawFd;
            let fd = file.as_raw_fd();
            unsafe {
                sceFsBfsExtendFile(fd, len as i64);
                libc::lseek(fd, 0, libc::SEEK_SET);
            }
        }
    }
    #[cfg(not(feature = "ps5"))]
    let _ = (file, path, size);
}
