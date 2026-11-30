use std::{
    ffi::{CString, OsString},
    fs,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

#[derive(Clone)]
pub struct Volume {
    pub mount: PathBuf,
    pub source: String,
    pub filesystem: String,
    pub total: u64,
    pub used: u64,
    pub available: u64,
}

#[derive(Clone)]
pub struct Drive {
    pub name: String,
    pub model: String,
    pub capacity: u64,
    pub rotational: bool,
}

pub fn volumes() -> Vec<Volume> {
    let Ok(mountinfo) = fs::read_to_string("/proc/self/mountinfo") else {
        return Vec::new();
    };
    let mut volumes = Vec::new();
    for line in mountinfo.lines() {
        let Some((fields, fs_fields)) = line.split_once(" - ") else {
            continue;
        };
        let Some(mount) = fields.split_whitespace().nth(4).map(unescape_mount) else {
            continue;
        };
        let mut fs_fields = fs_fields.split_whitespace();
        let (Some(kind), Some(source)) = (fs_fields.next(), fs_fields.next()) else {
            continue;
        };
        let root = mount == Path::new("/");
        let local = source.starts_with("/dev/") || matches!(kind, "zfs" | "bcachefs");
        if !root && (!local || kind == "squashfs" || mount.starts_with("/run")) {
            continue;
        }
        if let Some((total, used, available)) = capacity(&mount)
            && total > 0
        {
            volumes.push(Volume {
                mount,
                source: unescape_mount(source).display().to_string(),
                filesystem: kind.into(),
                total,
                used,
                available,
            });
        }
    }
    volumes.sort_by(|a, b| a.mount.cmp(&b.mount));
    volumes.dedup_by(|a, b| a.mount == b.mount);
    volumes
}

fn unescape_mount(text: &str) -> PathBuf {
    let mut output = Vec::with_capacity(text.len());
    let mut bytes = text.as_bytes().iter().copied();
    while let Some(byte) = bytes.next() {
        if byte == b'\\' {
            let digits: Vec<_> = bytes.by_ref().take(3).collect();
            if digits.len() == 3
                && digits.iter().all(|byte| (b'0'..=b'7').contains(byte))
                && digits[0] <= b'3'
            {
                output.push((digits[0] - b'0') * 64 + (digits[1] - b'0') * 8 + digits[2] - b'0');
            } else {
                output.push(byte);
                output.extend(digits);
            }
        } else {
            output.push(byte);
        }
    }
    PathBuf::from(OsString::from_vec(output))
}

fn capacity(path: &Path) -> Option<(u64, u64, u64)> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut raw = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: statvfs receives a NUL-terminated path and valid space for its output.
    if unsafe { libc::statvfs(path.as_ptr(), raw.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: the successful call initialized the struct.
    let data = unsafe { raw.assume_init() };
    let unit = if data.f_frsize == 0 {
        data.f_bsize
    } else {
        data.f_frsize
    };
    Some((
        data.f_blocks.saturating_mul(unit),
        data.f_blocks
            .saturating_sub(data.f_bfree)
            .saturating_mul(unit),
        data.f_bavail.saturating_mul(unit),
    ))
}

pub fn drives() -> Vec<Drive> {
    let Ok(entries) = fs::read_dir("/sys/block") else {
        return Vec::new();
    };
    let mut drives: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let root = entry.path();
            if !root.join("device").is_dir() {
                return None;
            }
            let sectors: u64 = fs::read_to_string(root.join("size"))
                .ok()?
                .trim()
                .parse()
                .ok()?;
            if sectors == 0 {
                return None;
            }
            Some(Drive {
                name: format!("/dev/{}", entry.file_name().to_string_lossy()),
                model: fs::read_to_string(root.join("device/model"))
                    .unwrap_or_default()
                    .trim()
                    .into(),
                capacity: sectors.saturating_mul(512),
                rotational: fs::read_to_string(root.join("queue/rotational"))
                    .is_ok_and(|value| value.trim() == "1"),
            })
        })
        .collect();
    drives.sort_by(|a, b| a.name.cmp(&b.name));
    drives
}

pub struct FolderScan {
    pub children: Vec<(PathBuf, u64)>,
    pub total: u64,
    pub skipped: usize,
}

pub fn scan_folder(path: &Path) -> std::io::Result<FolderScan> {
    let root = fs::symlink_metadata(path)?;
    if !root.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Elige una carpeta real.",
        ));
    }
    let mut report = FolderScan {
        children: Vec::new(),
        total: 0,
        skipped: 0,
    };
    let mut hard_links = std::collections::HashSet::new();
    for child in fs::read_dir(path)? {
        let Ok(child) = child else {
            report.skipped += 1;
            continue;
        };
        let child = child.path();
        match fs::symlink_metadata(&child) {
            Ok(metadata) if metadata.dev() == root.dev() => {}
            Ok(_) => continue,
            Err(_) => {
                report.skipped += 1;
                continue;
            }
        }
        let mut size: u64 = 0;
        for item in WalkDir::new(&child)
            .follow_links(false)
            .follow_root_links(false)
            .same_file_system(true)
        {
            let metadata = item.and_then(|item| item.metadata());
            let Ok(metadata) = metadata else {
                report.skipped += 1;
                continue;
            };
            if metadata.dev() != root.dev()
                || (metadata.nlink() > 1
                    && !metadata.is_dir()
                    && !hard_links.insert((metadata.dev(), metadata.ino())))
            {
                continue;
            }
            size = size.saturating_add(metadata.blocks().saturating_mul(512));
        }
        report.total = report.total.saturating_add(size);
        report
            .children
            .push((PathBuf::from(child.file_name().unwrap_or_default()), size));
    }
    report
        .children
        .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    report.children.truncate(30);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_fields_preserve_escaped_characters() {
        assert_eq!(
            unescape_mount(r"/mnt/Mi\040disco\1341"),
            Path::new("/mnt/Mi disco\\1")
        );
    }

    #[test]
    fn running_system_has_root_capacity() {
        let root = volumes()
            .into_iter()
            .find(|volume| volume.mount == Path::new("/"))
            .unwrap();
        assert!(root.total > 0);
        assert!(root.used <= root.total && root.available <= root.total);
    }
}
