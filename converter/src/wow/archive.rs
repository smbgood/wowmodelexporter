use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use mpq::Archive;

/// Deterministic MPQ reader with byte caching.
///
/// Lookup order matches the client: the highest numbered patch first
/// (`patch-9` ... `patch-2`), then `patch`, then the base archives.
/// Archives stay open after their first lookup.
pub struct ArchiveSet {
    root: PathBuf,
    archives: Vec<PathBuf>,
    open: RefCell<Vec<Option<Archive>>>,
    cache: RefCell<HashMap<String, Vec<u8>>>,
}

/// Sort key: lower sorts first (higher priority).
fn archive_priority(path: &Path) -> (u8, std::cmp::Reverse<String>) {
    let stem = path
        .file_stem()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if let Some(suffix) = stem.strip_prefix("patch-") {
        // Zero-pad numbers so patch-10 outranks patch-9; letters sort after digits.
        let key = match suffix.parse::<u32>() {
            Ok(n) => format!("{n:08}"),
            Err(_) => format!("~{suffix}"),
        };
        (0, std::cmp::Reverse(key))
    } else if stem == "patch" {
        (1, std::cmp::Reverse(String::new()))
    } else {
        (2, std::cmp::Reverse(stem))
    }
}

impl ArchiveSet {
    pub fn open(root: &Path) -> Result<Self> {
        let mut archives = Vec::new();
        for entry in
            fs::read_dir(root).with_context(|| format!("read dir {}", root.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            let is_mpq = path
                .extension()
                .map(|ext| ext.to_string_lossy().to_ascii_lowercase() == "mpq")
                .unwrap_or(false);
            if is_mpq {
                archives.push(path);
            }
        }

        archives.sort_by_key(|p| archive_priority(p));

        Ok(Self {
            root: root.to_path_buf(),
            open: RefCell::new((0..archives.len()).map(|_| None).collect()),
            archives,
            cache: RefCell::new(HashMap::new()),
        })
    }

    pub fn has_mpq_hint(&self) -> bool {
        !self.archives.is_empty()
    }

    pub fn archives(&self) -> &[PathBuf] {
        &self.archives
    }

    pub fn read_file(&self, file_path: &str) -> Result<Vec<u8>> {
        let normalized = file_path.replace('/', "\\").to_ascii_lowercase();
        if let Some(cached) = self.cache.borrow().get(&normalized) {
            return Ok(cached.clone());
        }

        let mut open = self.open.borrow_mut();
        for (index, archive_path) in self.archives.iter().enumerate() {
            if open[index].is_none() {
                open[index] = Some(
                    Archive::open(archive_path)
                        .with_context(|| format!("open MPQ {}", archive_path.display()))?,
                );
            }
            let archive = open[index].as_mut().expect("archive opened above");
            match archive.open_file(&normalized) {
                Ok(file) => {
                    let mut out = vec![0u8; file.size() as usize];
                    file.read(archive, &mut out).with_context(|| {
                        format!("read {normalized} from {}", archive_path.display())
                    })?;
                    self.cache.borrow_mut().insert(normalized.clone(), out.clone());
                    return Ok(out);
                }
                Err(_) => continue,
            }
        }

        bail!(
            "file not found in MPQ set rooted at {}: {}",
            self.root.display(),
            normalized
        )
    }

}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn open_empty_dir_yields_no_archives() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!("wme_archive_set_{nanos}"));
        fs::create_dir_all(&tmp).expect("create temp dir");
        let set = ArchiveSet::open(&tmp).expect("open archive set");
        assert!(set.archives().is_empty());
        fs::remove_dir_all(&tmp).expect("cleanup");
    }

    #[test]
    fn patches_outrank_base_archives_highest_first() {
        let mut names = [
            "base.MPQ", "patch.MPQ", "patch-2.MPQ", "patch-9.mpq", "texture.MPQ", "wmo.MPQ",
            "patch-3.mpq", "model.MPQ",
        ]
        .map(PathBuf::from)
        .to_vec();
        names.sort_by_key(|p| archive_priority(p));
        let order = names
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            &order[..4],
            ["patch-9.mpq", "patch-3.mpq", "patch-2.MPQ", "patch.MPQ"]
        );
    }
}
