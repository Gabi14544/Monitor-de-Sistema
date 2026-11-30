//! Scans known user directories before removing any of their existing entries.
use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, CWD, Dir, FileType, Mode, OFlags, ResolveFlags, Stat},
    io::{Errno, Result},
};
use std::{
    collections::HashMap,
    ffi::{CStr, CString},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub enum Kind {
    Thumbnails,
    ShaderCache,
    Trash,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Thumbnails, Self::ShaderCache, Self::Trash];

    pub fn title(self) -> &'static str {
        match self {
            Self::Thumbnails => "Miniaturas",
            Self::ShaderCache => "Caché gráfica de Mesa",
            Self::Trash => "Papelera personal",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Thumbnails => "Vistas previas que se pueden regenerar.",
            Self::ShaderCache => "Caché de sombreadores regenerable.",
            Self::Trash => "Archivos que enviaste a la papelera de tu usuario.",
        }
    }
}

#[derive(Default)]
pub struct Report {
    pub items: usize,
    pub bytes: u64,
    pub skipped: usize,
}

impl Report {
    fn add(&mut self, other: &Self) {
        self.items += other.items;
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.skipped += other.skipped;
    }
}

pub struct Preview {
    pub kind: Kind,
    pub report: Report,
    roots: Vec<Root>,
    trash_info: Option<Root>,
}

struct Root {
    path: PathBuf,
    metadata: Stat,
    entries: Vec<Entry>,
}

struct Entry {
    name: CString,
    metadata: Stat,
    children: Vec<Entry>,
}

const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

pub fn preview(kind: Kind, cache: &Path, data: &Path) -> Preview {
    let mut report = Report::default();
    let roots: Vec<_> = match kind {
        Kind::Thumbnails => vec![cache.join("thumbnails")],
        Kind::ShaderCache => ["mesa_shader_cache", "mesa_shader_cache_db"]
            .map(|name| cache.join(name))
            .to_vec(),
        Kind::Trash => vec![data.join("Trash/files")],
    }
    .into_iter()
    .filter_map(|path| {
        let root = scan_root(path, &mut report.skipped)?;
        for entry in &root.entries {
            estimate(entry, &mut report);
        }
        Some(root)
    })
    .collect();
    let trash_info = if kind == Kind::Trash && !roots.is_empty() {
        scan_root(data.join("Trash/info"), &mut report.skipped)
    } else {
        None
    };
    Preview {
        kind,
        report,
        roots,
        trash_info,
    }
}

fn root_fd(path: &Path) -> Result<OwnedFd> {
    fs::openat2(
        CWD,
        path,
        DIR_FLAGS,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )
}

fn child_fd(parent: &OwnedFd, name: &CStr) -> Result<OwnedFd> {
    fs::openat2(
        parent,
        name,
        DIR_FLAGS,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )
}

fn scan_root(path: PathBuf, skipped: &mut usize) -> Option<Root> {
    let result = root_fd(&path).and_then(|fd| {
        let metadata = fs::fstat(&fd)?;
        let entries = scan_children(&fd, skipped)?;
        Ok(Root {
            path,
            metadata,
            entries,
        })
    });
    match result {
        Ok(root) => Some(root),
        Err(Errno::NOENT) => None,
        Err(_) => {
            *skipped += 1;
            None
        }
    }
}

fn scan_children(fd: &OwnedFd, skipped: &mut usize) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in Dir::read_from(fd)? {
        let Ok(item) = item else {
            *skipped += 1;
            break;
        };
        let name = item.file_name();
        if name == c"." || name == c".." {
            continue;
        }
        let entry = fs::statat(fd, name, AtFlags::SYMLINK_NOFOLLOW).and_then(|metadata| {
            let children = match FileType::from_raw_mode(metadata.st_mode) {
                FileType::Directory => {
                    let child = child_fd(fd, name)?;
                    if !same_inode(&metadata, &fs::fstat(&child)?) {
                        return Err(Errno::STALE);
                    }
                    scan_children(&child, skipped)?
                }
                FileType::RegularFile | FileType::Symlink => Vec::new(),
                _ => return Err(Errno::INVAL),
            };
            Ok(Entry {
                name: name.to_owned(),
                metadata,
                children,
            })
        });
        match entry {
            Ok(entry) => entries.push(entry),
            Err(_) => *skipped += 1,
        }
    }
    Ok(entries)
}

fn estimate(entry: &Entry, report: &mut Report) {
    report.items += 1;
    report.bytes = report.bytes.saturating_add(reclaimable(&entry.metadata));
    for child in &entry.children {
        estimate(child, report);
    }
}

fn reclaimable(metadata: &Stat) -> u64 {
    if FileType::from_raw_mode(metadata.st_mode) == FileType::RegularFile && metadata.st_nlink == 1
    {
        return u64::try_from(metadata.st_blocks)
            .unwrap_or_default()
            .saturating_mul(512);
    }
    0
}

fn same_inode(a: &Stat, b: &Stat) -> bool {
    a.st_dev == b.st_dev
        && a.st_ino == b.st_ino
        && FileType::from_raw_mode(a.st_mode) == FileType::from_raw_mode(b.st_mode)
}

fn reopen(root: &Root) -> Result<OwnedFd> {
    let fd = root_fd(&root.path)?;
    if !same_inode(&root.metadata, &fs::fstat(&fd)?) {
        return Err(Errno::STALE);
    }
    Ok(fd)
}

pub fn apply(previews: &[Preview]) -> Report {
    let mut report = Report::default();
    for preview in previews {
        let trash_info = preview.trash_info.as_ref().and_then(|root| {
            let entries: HashMap<_, _> = root
                .entries
                .iter()
                .map(|entry| (entry.name.as_c_str(), entry))
                .collect();
            reopen(root).ok().map(|fd| (fd, entries))
        });
        for root in &preview.roots {
            let Ok(fd) = reopen(root) else {
                report.skipped += root.entries.len();
                continue;
            };
            for entry in &root.entries {
                if remove_entry(&fd, entry, &mut report)
                    && let Some((info, entries)) = &trash_info
                {
                    let mut name = entry.name.as_bytes().to_vec();
                    name.extend_from_slice(b".trashinfo");
                    if let Ok(name) = CString::new(name)
                        && let Some(metadata) = entries.get(name.as_c_str())
                        && FileType::from_raw_mode(metadata.metadata.st_mode)
                            == FileType::RegularFile
                    {
                        let mut info_report = Report::default();
                        remove_entry(info, metadata, &mut info_report);
                        report.skipped += info_report.skipped;
                    }
                }
            }
        }
    }
    report
}

fn remove_entry(fd: &OwnedFd, entry: &Entry, report: &mut Report) -> bool {
    let mut remove = || -> Result<Report> {
        let current = fs::statat(fd, &entry.name, AtFlags::SYMLINK_NOFOLLOW)?;
        if !same_inode(&entry.metadata, &current) {
            return Err(Errno::STALE);
        }
        if FileType::from_raw_mode(current.st_mode) == FileType::Directory {
            let child = child_fd(fd, &entry.name)?;
            if !same_inode(&current, &fs::fstat(&child)?) {
                return Err(Errno::STALE);
            }
            for item in &entry.children {
                remove_entry(&child, item, report);
            }
            if !same_inode(
                &current,
                &fs::statat(fd, &entry.name, AtFlags::SYMLINK_NOFOLLOW)?,
            ) {
                return Err(Errno::STALE);
            }
            fs::unlinkat(fd, &entry.name, AtFlags::REMOVEDIR)?;
        } else {
            if entry.metadata.st_ctime != current.st_ctime
                || entry.metadata.st_ctime_nsec != current.st_ctime_nsec
            {
                return Err(Errno::STALE);
            }
            fs::unlinkat(fd, &entry.name, AtFlags::empty())?;
        }
        Ok(Report {
            items: 1,
            bytes: reclaimable(&current),
            skipped: 0,
        })
    };
    match remove() {
        Ok(removed) => {
            report.add(&removed);
            true
        }
        Err(_) => {
            report.skipped += 1;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self as stdfs, create_dir_all, write};

    fn scratch(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("monitor-cleanup-{}-{name}", std::process::id()));
        create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn only_previewed_items_are_removed_and_links_are_never_followed() {
        let path = scratch("scope");
        let cache = path.join("thumbnails/normal");
        create_dir_all(&cache).unwrap();
        write(cache.join("old"), b"old").unwrap();
        write(path.join("document"), b"keep").unwrap();
        std::os::unix::fs::symlink(path.join("document"), cache.join("link")).unwrap();
        let plan = preview(Kind::Thumbnails, &path, &path);
        assert_eq!(plan.report.items, 3);
        write(cache.join("new"), b"new").unwrap();
        let report = apply(&[plan]);
        assert_eq!(report.items, 2);
        assert_eq!(report.skipped, 1);
        assert!(cache.join("new").exists());
        assert!(path.join("document").exists());
        assert!(stdfs::symlink_metadata(cache.join("link")).is_err());
        stdfs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_replaced_directory_is_left_untouched() {
        let path = scratch("replacement");
        let cache = path.join("thumbnails");
        create_dir_all(&cache).unwrap();
        write(cache.join("same"), b"old").unwrap();
        let plan = preview(Kind::Thumbnails, &path, &path);
        stdfs::rename(&cache, path.join("previous")).unwrap();
        create_dir_all(&cache).unwrap();
        write(cache.join("same"), b"new").unwrap();
        assert_eq!(apply(&[plan]).items, 0);
        assert_eq!(stdfs::read(cache.join("same")).unwrap(), b"new");
        stdfs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn trash_removes_metadata_for_the_deleted_data() {
        let path = scratch("trash");
        let trash = path.join("Trash");
        create_dir_all(trash.join("files")).unwrap();
        create_dir_all(trash.join("info")).unwrap();
        write(trash.join("files/old"), b"old").unwrap();
        write(trash.join("info/old.trashinfo"), b"metadata").unwrap();
        write(trash.join("info/other.trashinfo"), b"metadata").unwrap();
        let plan = preview(Kind::Trash, &path, &path);
        assert_eq!(apply(&[plan]).items, 1);
        assert!(!trash.join("info/old.trashinfo").exists());
        assert!(trash.join("info/other.trashinfo").exists());
        stdfs::remove_dir_all(path).unwrap();
    }
}
