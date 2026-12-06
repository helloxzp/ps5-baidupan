// 本地文件系统浏览模块
//
// 提供模拟操作系统文件资源管理器的能力，用于上传文件选择

mod guard;
pub use guard::{DELETING, DELETING_PREFIX};
mod service;
mod types;

pub use guard::PathGuard;
pub use service::FilesystemService;
pub use types::*;
