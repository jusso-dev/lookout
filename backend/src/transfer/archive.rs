//! Reading uploaded zip archives safely (#180).
//!
//! Nothing is ever written to disk. Before any entry is decompressed the
//! central directory is checked: entry count, path traversal (`..`,
//! absolute paths, drive letters, backslashes), nesting depth, symlinks
//! and encrypted entries. A wanted entry is then read through a reader
//! capped at its declared size and at the total limit, so a zip bomb that
//! lies about its sizes still stops at the cap.

use std::io::{Cursor, Read};

use zip::ZipArchive;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_entries: usize,
    /// Total bytes decompressed across every entry read.
    pub max_expanded: u64,
    /// Path components, for example `a/b/c.json` is 3.
    pub max_depth: usize,
    /// Expanded size over compressed size for any one entry.
    pub max_ratio: u64,
    /// Most bytes [`SafeArchive::read`] returns for one entry.
    pub max_read: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_entries: 1000,
            max_expanded: 100 * 1024 * 1024,
            max_depth: 8,
            max_ratio: 200,
            max_read: 50 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArchiveError {
    #[error("the file is not a readable zip archive")]
    NotZip,
    #[error("the archive has more than {0} entries")]
    TooManyEntries(usize),
    #[error("the archive has several entries with the same name")]
    DuplicateNames,
    #[error("entry {0:?} has an unsafe path")]
    UnsafePath(String),
    #[error("entry {0:?} is nested more than {1} levels deep")]
    TooDeep(String, usize),
    #[error("entry {0:?} is a symbolic link")]
    Symlink(String),
    #[error("entry {0:?} is encrypted")]
    Encrypted(String),
    #[error("entry {0:?} expands too much (possible zip bomb)")]
    Bomb(String),
    #[error("the archive expands past {0} bytes")]
    TooLarge(u64),
    #[error("entry {0:?} is larger than {1} bytes")]
    EntryTooLarge(String, u64),
    #[error("entry {0:?} could not be read")]
    Unreadable(String),
}

/// A checked archive held in memory.
pub struct SafeArchive {
    zip: ZipArchive<Cursor<Vec<u8>>>,
    names: Vec<String>,
    limits: Limits,
    expanded: u64,
}

impl SafeArchive {
    /// Open and check every entry's metadata.
    pub fn open(bytes: Vec<u8>, limits: Limits) -> Result<Self, ArchiveError> {
        let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| ArchiveError::NotZip)?;
        if zip.len() > limits.max_entries {
            return Err(ArchiveError::TooManyEntries(limits.max_entries));
        }
        // The reader keeps one entry per name, so repeated names would hide
        // entries from these checks; refuse them.
        if zip.has_duplicate_names() {
            return Err(ArchiveError::DuplicateNames);
        }
        let mut names = Vec::with_capacity(zip.len());
        let mut declared = 0u64;
        for i in 0..zip.len() {
            let entry = zip.by_index_raw(i).map_err(|_| ArchiveError::NotZip)?;
            let name = entry.name().map_err(|_| ArchiveError::NotZip)?.into_owned();
            check_path(&name, limits.max_depth)?;
            if entry.enclosed_name().is_none() {
                return Err(ArchiveError::UnsafePath(name));
            }
            if entry.is_symlink() {
                return Err(ArchiveError::Symlink(name));
            }
            if entry.encrypted() {
                return Err(ArchiveError::Encrypted(name));
            }
            if entry.size() > entry.compressed_size().max(1) * limits.max_ratio
                && entry.size() > 1024 * 1024
            {
                return Err(ArchiveError::Bomb(name));
            }
            declared = declared.saturating_add(entry.size());
            if declared > limits.max_expanded {
                return Err(ArchiveError::TooLarge(limits.max_expanded));
            }
            names.push(name);
        }
        Ok(Self {
            zip,
            names,
            limits,
            expanded: 0,
        })
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Read one entry by exact name, capped at its declared size and the
    /// remaining total budget.
    pub fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, ArchiveError> {
        let Some(index) = self.names.iter().position(|n| n == name) else {
            return Ok(None);
        };
        let mut entry = self
            .zip
            .by_index(index)
            .map_err(|_| ArchiveError::Unreadable(name.into()))?;
        if entry.is_dir() {
            return Ok(None);
        }
        if entry.size() > self.limits.max_read {
            return Err(ArchiveError::EntryTooLarge(
                name.into(),
                self.limits.max_read,
            ));
        }
        let budget = self.limits.max_expanded - self.expanded;
        let cap = entry.size().min(budget);
        let mut out = Vec::new();
        (&mut entry)
            .take(cap + 1)
            .read_to_end(&mut out)
            .map_err(|_| ArchiveError::Unreadable(name.into()))?;
        if out.len() as u64 > cap {
            return Err(if cap == budget {
                ArchiveError::TooLarge(self.limits.max_expanded)
            } else {
                // More data than the header declared.
                ArchiveError::Bomb(name.into())
            });
        }
        self.expanded += out.len() as u64;
        Ok(Some(out))
    }
}

/// Refuse absolute paths, drive letters, `..`, backslashes, NUL and paths
/// nested too deep.
fn check_path(name: &str, max_depth: usize) -> Result<(), ArchiveError> {
    let unsafe_path = name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.as_bytes().get(1) == Some(&b':')
        || name.split('/').any(|part| part == "..");
    if unsafe_path {
        return Err(ArchiveError::UnsafePath(name.into()));
    }
    let depth = name
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .count();
    if depth > max_depth {
        return Err(ArchiveError::TooDeep(name.into(), max_depth));
    }
    Ok(())
}

/// Whether `bytes` start like a zip archive.
pub fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    /// Build a zip in memory from `(name, contents)`.
    pub fn build(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn reads_a_normal_archive() {
        let bytes = build(&[("url-watches.json", b"{}"), ("abc/history.txt", b"x")]);
        assert!(is_zip(&bytes));
        let mut a = SafeArchive::open(bytes, Limits::default()).unwrap();
        assert_eq!(a.read("url-watches.json").unwrap().unwrap(), b"{}");
        assert!(a.read("missing").unwrap().is_none());
    }

    #[test]
    fn refuses_traversal_and_absolute_paths() {
        for name in [
            "../evil.json",
            "a/../../evil",
            "/etc/passwd",
            "C:/windows/x",
            "a\\..\\b",
        ] {
            let err = SafeArchive::open(build(&[(name, b"x")]), Limits::default())
                .err()
                .unwrap();
            assert!(matches!(err, ArchiveError::UnsafePath(_)), "{name}: {err}");
        }
    }

    #[test]
    fn refuses_deep_nesting_and_too_many_entries() {
        let deep = "a/".repeat(10) + "x";
        let err = SafeArchive::open(build(&[(&deep, b"x")]), Limits::default())
            .err()
            .unwrap();
        assert!(matches!(err, ArchiveError::TooDeep(..)), "{err}");
        let names: Vec<String> = (0..5).map(|i| format!("f{i}")).collect();
        let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
        let limits = Limits {
            max_entries: 4,
            ..Limits::default()
        };
        let err = SafeArchive::open(build(&entries), limits).err().unwrap();
        assert_eq!(err, ArchiveError::TooManyEntries(4));
    }

    #[test]
    fn refuses_zip_bombs() {
        // 50 MiB of zeros compresses to about 50 KiB: a ratio near 1000.
        let zeros = vec![0u8; 50 * 1024 * 1024];
        let err = SafeArchive::open(build(&[("bomb.json", &zeros)]), Limits::default())
            .err()
            .unwrap();
        assert!(matches!(err, ArchiveError::Bomb(_)), "{err}");
        // A total over the limit is refused before anything is inflated.
        let limits = Limits {
            max_expanded: 1024,
            ..Limits::default()
        };
        let err = SafeArchive::open(build(&[("a", &[1u8; 2048][..])]), limits)
            .err()
            .unwrap();
        assert_eq!(err, ArchiveError::TooLarge(1024));
    }

    #[test]
    fn refuses_duplicate_names() {
        // ZipWriter refuses duplicates, so patch a second name in place.
        let mut bytes = build(&[("url-watches.json", b"{}"), ("url-watches.jsoo", b"{}")]);
        let (from, to) = (b"url-watches.jsoo", b"url-watches.json");
        let mut i = 0;
        while let Some(pos) = bytes[i..].windows(from.len()).position(|w| w == from) {
            bytes[i + pos..i + pos + to.len()].copy_from_slice(to);
            i += pos + to.len();
        }
        let err = SafeArchive::open(bytes, Limits::default()).err().unwrap();
        assert_eq!(err, ArchiveError::DuplicateNames);
    }

    #[test]
    fn refuses_garbage() {
        assert_eq!(
            SafeArchive::open(b"not a zip".to_vec(), Limits::default())
                .err()
                .unwrap(),
            ArchiveError::NotZip
        );
    }
}
