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
