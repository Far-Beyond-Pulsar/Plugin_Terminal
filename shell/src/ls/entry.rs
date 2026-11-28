//! One listed file: what the system says about it, and how it sorts.

use std::cmp::Ordering;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::options::{Options, Sort, TimeField};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Pipes and sockets are files of their own only on Unix.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) enum Kind {
    Directory,
    Link,
    Program,
    Pipe,
    Socket,
    File,
}

pub(super) struct Entry {
    /// What is printed: the file name, or the operand as typed.
    pub name: String,
    pub path: PathBuf,
    /// `None` when the system would not describe the file; it is still listed.
    pub metadata: Option<Metadata>,
}

impl Entry {
    pub fn new(name: String, path: PathBuf, metadata: Option<Metadata>) -> Self {
        Self {
            name,
            path,
            metadata,
        }
    }

    pub fn kind(&self) -> Kind {
        let Some(metadata) = &self.metadata else {
            return Kind::File;
        };
        if metadata.is_symlink() {
            return Kind::Link;
        }
        if metadata.is_dir() {
            return Kind::Directory;
        }
        special(metadata).unwrap_or_else(|| {
            if is_program(&self.path, metadata) {
                Kind::Program
            } else {
                Kind::File
            }
        })
    }

    pub fn is_directory(&self) -> bool {
        self.metadata.as_ref().is_some_and(Metadata::is_dir)
    }

    pub fn size(&self) -> u64 {
        self.metadata.as_ref().map_or(0, Metadata::len)
    }

    /// The bytes the file takes on disk.
    pub fn allocated(&self) -> u64 {
        self.metadata.as_ref().map_or(0, allocated)
    }

    pub fn time(&self, field: TimeField) -> Option<SystemTime> {
        let metadata = self.metadata.as_ref()?;
        match field {
            TimeField::Modified => metadata.modified().ok(),
            TimeField::Accessed => metadata.accessed().ok(),
            TimeField::Changed => changed(metadata),
            TimeField::Created => metadata.created().ok(),
        }
    }

    fn extension(&self) -> &str {
        match self.name.rfind('.') {
            Some(0) | None => "",
            Some(dot) => &self.name[dot..],
        }
    }
}

#[cfg(unix)]
fn special(metadata: &Metadata) -> Option<Kind> {
    use std::os::unix::fs::FileTypeExt;
    let kind = metadata.file_type();
    if kind.is_fifo() {
        Some(Kind::Pipe)
    } else if kind.is_socket() {
        Some(Kind::Socket)
    } else {
        None
    }
}

#[cfg(not(unix))]
fn special(_: &Metadata) -> Option<Kind> {
    None
}

#[cfg(unix)]
fn is_program(_: &Path, metadata: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_program(path: &Path, _: &Metadata) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["exe", "com", "bat", "cmd", "ps1"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

#[cfg(unix)]
fn allocated(metadata: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.blocks() * 512
}

/// Windows reports no block count here; assume 4 KiB clusters.
#[cfg(not(unix))]
fn allocated(metadata: &Metadata) -> u64 {
    if metadata.is_file() {
        metadata.len().div_ceil(4096) * 4096
    } else {
        0
    }
}

#[cfg(unix)]
fn changed(metadata: &Metadata) -> Option<SystemTime> {
    use std::os::unix::fs::MetadataExt;
    let seconds = u64::try_from(metadata.ctime()).ok()?;
    Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
}

#[cfg(not(unix))]
fn changed(metadata: &Metadata) -> Option<SystemTime> {
    metadata.created().ok()
}

/// Letters ignore case and a leading dot is skipped, as `ls` sorts in an
/// English locale.
fn by_name(a: &str, b: &str) -> Ordering {
    let key = |name: &str| {
        name.trim_start_matches('.')
            .chars()
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    key(a).cmp(&key(b)).then_with(|| a.cmp(b))
}

/// Runs of digits compare as numbers: `file9` before `file10`.
fn by_version(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a, b);
    loop {
        let digits = |text: &str| text.len() - text.trim_start_matches(char::is_numeric).len();
        let (l, r) = (digits(left), digits(right));
        if l > 0 && r > 0 {
            let x = left[..l].trim_start_matches('0');
            let y = right[..r].trim_start_matches('0');
            let order = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if order != Ordering::Equal {
                return order;
            }
            (left, right) = (&left[l..], &right[r..]);
            continue;
        }
        match (left.chars().next(), right.chars().next()) {
            (Some(x), Some(y)) if x == y => {
                left = &left[x.len_utf8()..];
                right = &right[y.len_utf8()..];
            }
            (x, y) => return x.cmp(&y).then_with(|| a.cmp(b)),
        }
    }
}

pub(super) fn sort(entries: &mut [Entry], options: &Options) {
    let sorting = options.sorting();
    if sorting != Sort::None {
        entries.sort_by(|a, b| {
            let order = match sorting {
                Sort::Name | Sort::None => Ordering::Equal,
                // Largest and newest first.
                Sort::Size => b.size().cmp(&a.size()),
                Sort::Time => b.time(options.time).cmp(&a.time(options.time)),
                Sort::Extension => a.extension().cmp(b.extension()),
                Sort::Version => by_version(&a.name, &b.name),
                Sort::Width => a.name.chars().count().cmp(&b.name.chars().count()),
            };
            order.then_with(|| by_name(&a.name, &b.name))
        });
        if options.reverse {
            entries.reverse();
        }
    }
    if options.directories_first && sorting != Sort::None {
        // Stable, so each group keeps its order.
        entries.sort_by_key(|entry| !entry.is_directory());
    }
}
