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

/// 存储路径统一处理。外接 M.2 扩展存储是两层挂载：/mnt/original_m2 是原始挂载，
/// /mnt/ext1 是叠在它上面的沙盒视图，物理同一批文件。待机时系统只卸沙盒、原始挂载一直在；
/// 攥着沙盒里的文件进待机会让 M.2 非正常断开、唤醒卡死（12-10 分析 + 实测）。
/// - m2_physical：要打开读写的落盘路径（下载）→ 原始挂载；路径一改 scheduler::is_external 返回 false，
///   按内置盘处理（请求待机保持、待机不暂停），12-10 实测待机 12 分半照常全速下载约 30 GB。USB 盘不变。
/// - m2_view：给只认下载目录的地方（本地文件、解压、安装、文件操作）用 → 沙盒视图。
pub mod storage {
    use std::path::{Path, PathBuf};

    const M2_VIEW: &str = "/mnt/ext1";
    const M2_PHYSICAL: &str = "/mnt/original_m2";

    /// /mnt/ext1/... → /mnt/original_m2/...（原始挂载存在时；非 PS5 原样）
    pub fn m2_physical(path: &Path) -> PathBuf {
        swap_prefix(path, M2_VIEW, M2_PHYSICAL, Path::new(M2_PHYSICAL).is_dir())
    }

    /// /mnt/original_m2/... → /mnt/ext1/...
    pub fn m2_view(path: &Path) -> PathBuf {
        swap_prefix(path, M2_PHYSICAL, M2_VIEW, true)
    }

    /// serde serialize_with：任务路径返回给前端时统一显示 /mnt/ext1（任务结构体只用于接口，不用于持久化）
    pub fn serialize_view<S: serde::Serializer>(path: &Path, s: S) -> Result<S::Ok, S::Error> {
        serde::Serialize::serialize(&m2_view(path), s)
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
            assert_eq!(m2_view(Path::new("/mnt/original_m2/download/a.bin")), PathBuf::from("/mnt/ext1/download/a.bin"));
            assert_eq!(m2_view(Path::new("/mnt/ext1/download/a.bin")), PathBuf::from("/mnt/ext1/download/a.bin"));
            // 改写后不算外接盘（待机保持、不暂停）；USB 仍算
            use crate::downloader::scheduler::is_external;
            assert!(!is_external(Path::new("/mnt/original_m2/download/a.bin")));
            assert!(is_external(Path::new("/mnt/usb0/y")));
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
