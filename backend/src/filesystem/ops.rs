//! 用户数据的文件操作统一放这里：新建文件夹、重命名、复制、移动、改权限、属性、算大小。
//! 删除见 [`super::delete`]。接口层（server/handlers）只管参数校验和返回信息，不直接碰文件系统。
//!
//! PS5 的坑都在这里处理一次：
//! - 跨挂载点不能 rename：PS5 内核碰到跨挂载点的 rename 会直接 panic（不是报 EXDEV），
//!   所以所有改名都走 [`rename_path`]，先比设备号。

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;

/// 改名 / 移动（同一个分区内）。目标已存在时报 AlreadyExists，不覆盖；跨分区报错，不碰内核的坑。
pub fn rename_path(from: &Path, to: &Path) -> io::Result<()> {
    let to_dir = to.parent().unwrap_or(Path::new("/"));
    if from.symlink_metadata()?.dev() != to_dir.metadata()?.dev() {
        return Err(io::Error::other("不在同一个分区，不能直接改名（要复制再删除）"));
    }
    if to.symlink_metadata().is_ok() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("已存在: {}", to.display())));
    }
    fs::rename(from, to)
}

/// 同一文件夹内改名，返回新路径
pub fn rename(path: &Path, new_name: &str) -> io::Result<PathBuf> {
    let target = path.with_file_name(new_name);
    rename_path(path, &target)?;
    Ok(target)
}

/// 新建文件夹，返回路径；已存在报 AlreadyExists
pub fn mkdir(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let target = dir.join(name);
    fs::create_dir(&target)?;
    Ok(target)
}

/// 改权限（八进制里的 0o7777 部分）；recursive 时连同里面的文件和子文件夹（跳过符号链接），返回改了几项
pub fn chmod(path: &Path, mode: u32, recursive: bool) -> io::Result<u64> {
    let set = |p: &Path| fs::set_permissions(p, fs::Permissions::from_mode(mode));
    if !recursive || !path.is_dir() {
        set(path)?;
        return Ok(1);
    }
    let mut n = 0;
    for entry in walkdir::WalkDir::new(path) {
        let entry = entry?;
        if !entry.path_is_symlink() {
            set(entry.path())?;
            n += 1;
        }
    }
    Ok(n)
}

#[derive(Serialize)]
pub struct StatInfo {
    pub path: String,
    pub name: String,
    /// file / directory / symlink / other
    pub kind: &'static str,
    pub link_target: Option<String>,
    pub size: u64,
    /// 权限位（八进制里的 0o7777 部分）
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub modified: i64,
    pub accessed: i64,
    pub changed: i64,
    /// 文件夹：里面的文件数 / 子文件夹数 / 总大小（size）；统计超过 3 秒就停，partial = true
    pub files: u64,
    pub dirs: u64,
    pub partial: bool,
}

/// 属性；文件夹顺带统计大小（最多 3 秒）。阻塞，放 spawn_blocking 里调。
pub fn stat(path: &Path) -> io::Result<StatInfo> {
    let lm = path.symlink_metadata()?;
    let is_link = lm.file_type().is_symlink();
    // 链接显示它指向的东西的大小 / 类型，权限和时间用链接本身的
    let m = if is_link { path.metadata().unwrap_or_else(|_| lm.clone()) } else { lm.clone() };
    let kind = if is_link { "symlink" } else if m.is_dir() { "directory" } else if m.is_file() { "file" } else { "other" };
    let (mut size, mut files, mut dirs, mut partial) = (m.len(), 0, 0, false);
    if m.is_dir() {
        size = 0;
        let deadline = Instant::now() + Duration::from_secs(3);
        for entry in walkdir::WalkDir::new(path).min_depth(1).into_iter().flatten() {
            if Instant::now() > deadline {
                partial = true;
                break;
            }
            if entry.file_type().is_dir() {
                dirs += 1;
            } else {
                files += 1;
                size += entry.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    Ok(StatInfo {
        path: path.display().to_string(),
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()),
        kind,
        link_target: is_link.then(|| fs::read_link(path).map(|t| t.display().to_string()).unwrap_or_default()),
        size,
        mode: lm.mode() & 0o7777,
        uid: lm.uid(),
        gid: lm.gid(),
        modified: lm.mtime(),
        accessed: lm.atime(),
        changed: lm.ctime(),
        files,
        dirs,
        partial,
    })
}

/// 文件 / 文件夹里所有文件的总大小
pub fn tree_size(path: &Path) -> u64 {
    walkdir::WalkDir::new(path)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(|e| e.metadata().map(|m| m.len()).unwrap_or(0))
        .sum()
}

/// dest 下与 src 同名、但不和已有文件冲突的路径：`a.txt` → `a (2).txt`
pub fn free_name(dest: &Path, src: &Path) -> PathBuf {
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let first = dest.join(&name);
    if first.symlink_metadata().is_err() {
        return first;
    }
    let is_dir = src.is_dir();
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && !is_dir => (&name[..i], &name[i..]),
        _ => (name.as_str(), ""),
    };
    (2..).map(|n| dest.join(format!("{stem} ({n}){ext}"))).find(|p| p.symlink_metadata().is_err()).unwrap()
}

/// 粘贴 src 到 dest 时会被覆盖掉的已有同名项；没有、或者那就是 src 自己（含 src 在它里面）时为 None
pub fn replace_target(src: &Path, dest: &Path, moving: bool) -> Option<PathBuf> {
    if moving && src.parent() == Some(dest) {
        return None; // 移回原处，什么都不做
    }
    let t = dest.join(src.file_name()?);
    (t.symlink_metadata().is_ok() && !src.starts_with(&t)).then_some(t)
}

/// 复制文件 / 文件夹（保留权限；符号链接复制成链接）。每写一块调一次 `progress(字节数)`，它返回错误就停（取消）。
pub fn copy_tree(src: &Path, dst: &Path, progress: &dyn Fn(u64) -> io::Result<()>) -> io::Result<()> {
    let meta = src.symlink_metadata()?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(src)?, dst)
    } else if ft.is_dir() {
        fs::create_dir(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_tree(&entry.path(), &dst.join(entry.file_name()), progress)?;
        }
        fs::set_permissions(dst, meta.permissions())
    } else {
        let mut from = fs::File::open(src)?;
        let mut to = fs::File::create(dst)?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            to.write_all(&buf[..n])?;
            progress(n as u64)?;
        }
        fs::set_permissions(dst, meta.permissions())
    }
}

/// 把 sources 复制或移动到文件夹 dest 里。重名时 overwrite 就替换掉已有的（复制先写到 " (2)"，
/// 写完才删旧的、改回原名，中途失败旧的还在），否则自动加 " (2)" 保留两者。
/// 同一分区内的移动直接改名；跨分区的复制完再删来源。`total(字节数)` 在开始复制前调用一次。
/// 出错时删掉复制了一半的目标，来源原封不动。
pub fn copy_or_move(
    sources: &[PathBuf],
    dest: &Path,
    moving: bool,
    overwrite: bool,
    total: impl FnOnce(u64),
    progress: &dyn Fn(u64) -> io::Result<()>,
) -> io::Result<()> {
    // 移动到原来所在的文件夹：什么都不用做
    let sources: Vec<&PathBuf> = sources.iter().filter(|s| !(moving && s.parent() == Some(dest))).collect();
    let dest_dev = dest.metadata()?.dev();
    let mut to_copy = Vec::new();
    for src in sources {
        let replace = if overwrite { replace_target(src, dest, moving) } else { None };
        let target = free_name(dest, src);
        if moving && src.symlink_metadata()?.dev() == dest_dev {
            match &replace {
                Some(old) => {
                    super::delete::delete(old)?;
                    rename_path(src, old)?;
                }
                None => rename_path(src, &target)?,
            }
            continue;
        }
        to_copy.push((src, target, replace));
    }
    total(to_copy.iter().map(|(s, _, _)| tree_size(s)).sum());
    for (src, target, replace) in &to_copy {
        if let Err(e) = copy_tree(src, target, progress) {
            let _ = super::delete::delete(target);
            return Err(e);
        }
        if let Some(old) = replace {
            super::delete::delete(old)?;
            rename_path(target, old)?;
        }
        if moving {
            match super::delete::delete(src) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_mkdir_free_name() {
        let t = tempfile::TempDir::new().unwrap();
        let d = mkdir(t.path(), "d").unwrap();
        assert_eq!(mkdir(t.path(), "d").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        fs::write(t.path().join("a.txt"), "x").unwrap();
        fs::write(t.path().join("b.txt"), "y").unwrap();
        assert_eq!(rename(&t.path().join("a.txt"), "b.txt").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(t.path().join("b.txt")).unwrap(), "y", "不能覆盖");
        let c = rename(&t.path().join("a.txt"), "c.txt").unwrap();
        assert_eq!(fs::read_to_string(c).unwrap(), "x");
        assert_eq!(free_name(t.path(), &t.path().join("b.txt")), t.path().join("b (2).txt"));
        assert_eq!(free_name(t.path(), &d), t.path().join("d (2)"));
    }
}
