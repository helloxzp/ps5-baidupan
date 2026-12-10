//! 删除用户数据（下载的文件、本地文件页的文件 / 文件夹、解压和压缩的半成品）统一走这里。
//!
//! 做法：先在原地改名成 `.__deleting-<纳秒>-<原名>`（同目录改名很快，原名立刻空出来，列表里任何模式都不显示），
//! 再在后台线程真正删除。PS5 上删一个几 GB 的文件要好几秒、几万个文件的文件夹要好几分钟，不能让请求等着。
//! payload 中途退出留下的残骸，下次列那个目录时接着删（[`resume_leftovers`]）。
//!
//! 程序自己的小文件（配置、数据库、WAL 等）不走这里，直接删。

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// 待删文件的名字前缀
pub const DELETING_PREFIX: &str = ".__deleting-";

/// 正在删的名字；不在这里的 `.__deleting-` 是删到一半 payload 退出留下的
static DELETING: LazyLock<Mutex<HashSet<OsString>>> = LazyLock::new(Default::default);

/// 是待删的名字（列目录时要藏起来）
pub fn is_deleting_name(name: &OsStr) -> bool {
    name.to_string_lossy().starts_with(DELETING_PREFIX)
}

/// 删除文件或文件夹（符号链接只删链接本身）。改名失败就返回错误，什么都不删；不存在时返回 NotFound。
pub fn delete(path: &Path) -> io::Result<()> {
    let trash = hide(path)?;
    std::thread::spawn(move || purge(&trash));
    Ok(())
}

/// 只删文件：是文件夹就报错不动（同 `remove_file`，免得误删整个目录）
pub fn delete_file(path: &Path) -> io::Result<()> {
    refuse_dir(path)?;
    delete(path)
}

/// 删一批文件（同 [`delete_file`]，不存在的跳过），全部删完后在后台线程里调用 `then`（如清理变空的目录）。
/// 返回已经藏起来（随后会删掉）的原路径。
pub fn delete_files(paths: &[PathBuf], then: impl FnOnce() + Send + 'static) -> Vec<PathBuf> {
    let mut hidden = Vec::new();
    let mut trashes = Vec::new();
    for path in paths {
        match refuse_dir(path).and_then(|()| hide(path)) {
            Ok(trash) => {
                hidden.push(path.clone());
                trashes.push(trash);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!("删除失败 {}: {}", path.display(), e),
        }
    }
    std::thread::spawn(move || {
        for trash in &trashes {
            purge(trash);
        }
        then();
    });
    hidden
}

/// 接着删 `dir` 里删到一半的残骸（payload 中途退出留下的 `.__deleting-…`）
pub fn resume_leftovers(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let name = entry.file_name();
        if is_deleting_name(&name) && DELETING.lock().unwrap().insert(name) {
            tracing::info!("接着删除上次没删完的 {}", entry.path().display());
            let path = entry.path();
            std::thread::spawn(move || purge(&path));
        }
    }
}

/// 还有没删完的（payload 退出前等一等之类的场合用）
pub fn pending() -> usize {
    DELETING.lock().unwrap().len()
}

fn refuse_dir(path: &Path) -> io::Result<()> {
    if path.symlink_metadata()?.is_dir() {
        return Err(io::Error::other(format!("{} 是文件夹，不是文件", path.display())));
    }
    Ok(())
}

/// 原地改名成待删的名字，返回新路径
fn hide(path: &Path) -> io::Result<PathBuf> {
    path.symlink_metadata()?; // 不存在就报 NotFound
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let trash_name = OsString::from(format!("{DELETING_PREFIX}{nanos}-{name}"));
    let trash = path.with_file_name(&trash_name);
    DELETING.lock().unwrap().insert(trash_name.clone());
    if let Err(e) = super::ops::rename_path(path, &trash) {
        DELETING.lock().unwrap().remove(&trash_name);
        return Err(e);
    }
    Ok(trash)
}

/// 真正删掉（阻塞）。改名失败时也可以直接拿原路径调它兜底。
pub fn purge(path: &Path) {
    let remove = || match path.symlink_metadata() {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(_) => Ok(()),
    };
    let mut r = remove();
    // 别的账户建的文件（如游戏运行时 uid 1 写的存档，文件夹 755 / 700）没权限删：
    // 提权后只靠身份还删不掉（12-10 实测），要先把整棵树改成 777 再删
    if r.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied) {
        #[cfg(feature = "ps5")]
        crate::server::handlers::pkg::escalate_once();
        tracing::info!("没有权限删除 {}，改成 777 后重试", path.display());
        open_up(path);
        r = remove();
    }
    if let Err(e) = r {
        tracing::error!("后台删除失败 {}: {}", path.display(), e);
    }
    if let Some(name) = path.file_name() {
        DELETING.lock().unwrap().remove(name);
    }
}

/// 把 `path` 及其下所有内容的权限改成 777（先改文件夹本身，才能进去列出里面的东西）；符号链接不跟
fn open_up(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = path.symlink_metadata() else { return };
    if meta.file_type().is_symlink() {
        return;
    }
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o777));
    if meta.is_dir() {
        if let Ok(rd) = std::fs::read_dir(path) {
            for entry in rd.flatten() {
                open_up(&entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 里面有别人只读的文件夹（游戏写的存档那种 500 / 700）：改成 777 后能删掉
    #[test]
    fn purge_opens_up_read_only_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let t = std::env::temp_dir().join(format!("bd-purge-ro-{}", std::process::id()));
        std::fs::create_dir_all(t.join("save/slot")).unwrap();
        std::fs::write(t.join("save/slot/data"), "x").unwrap();
        std::fs::set_permissions(t.join("save/slot"), std::fs::Permissions::from_mode(0o500)).unwrap();
        std::fs::set_permissions(t.join("save"), std::fs::Permissions::from_mode(0o500)).unwrap();
        purge(&t);
        assert!(!t.exists(), "只读文件夹也应删掉");
    }

    #[test]
    fn delete_hides_then_removes() {
        let t = std::env::temp_dir().join(format!("bd-delete-test-{}", std::process::id()));
        std::fs::create_dir_all(t.join("d/sub")).unwrap();
        std::fs::write(t.join("d/sub/f"), "x").unwrap();
        std::fs::write(t.join("a"), "x").unwrap();
        std::fs::write(t.join("b"), "x").unwrap();

        assert!(delete_file(&t.join("d")).is_err(), "delete_file 不能删文件夹");
        assert!(t.join("d").exists());
        assert_eq!(delete(&t.join("missing")).unwrap_err().kind(), io::ErrorKind::NotFound);

        delete(&t.join("d")).unwrap();
        assert!(!t.join("d").exists(), "原名应立刻空出来");
        let (tx, rx) = std::sync::mpsc::channel();
        let hidden = delete_files(&[t.join("a"), t.join("missing"), t.join("b")], move || tx.send(()).unwrap());
        assert_eq!(hidden, vec![t.join("a"), t.join("b")]);
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();

        for _ in 0..250 {
            if std::fs::read_dir(&t).unwrap().next().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(std::fs::read_dir(&t).unwrap().next().is_none(), "后台应删干净");
        std::fs::remove_dir(&t).unwrap();
    }
}
