//! Directory listing for the right-hand pane.

use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};

use crate::m3u;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Dir,
    Audio,
    Playlist,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub name: String,
    pub path: PathBuf,
    pub kind: Kind,
}

/// Folders first, then files, each in natural order. Hidden (dot) entries
/// and files that are neither audio nor playlists are left out.
pub fn list_dir(dir: &Path) -> io::Result<Vec<Item>> {
    let mut items = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        // fs::metadata follows symlinks, unlike DirEntry::file_type.
        let kind = if std::fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
            Kind::Dir
        } else if m3u::is_audio(&path) {
            Kind::Audio
        } else if m3u::is_playlist(&path) {
            Kind::Playlist
        } else {
            continue;
        };
        items.push(Item { name, path, kind });
    }
    items.sort_by(|a, b| {
        (a.kind == Kind::Dir)
            .cmp(&(b.kind == Kind::Dir))
            .reverse()
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
    Ok(items)
}

/// Every folder, audio file and playlist under a search root, for
/// as-you-type filtering. Built once (on a background thread) and kept.
pub struct Index {
    /// Lowercased file name, and the item with its name set to the path
    /// relative to the root.
    entries: Vec<(String, Item)>,
}

impl Index {
    /// Walks the tree depth-first in display order, so results come out
    /// grouped by folder. Unreadable folders are skipped, and symlinked
    /// folders are listed but not entered, so loops can't happen.
    pub fn build(root: &Path) -> Self {
        fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, Item)>) {
            let Ok(items) = list_dir(dir) else { return };
            for mut item in items {
                let lower = item.name.to_lowercase();
                let enter = item.kind == Kind::Dir
                    && depth < 64
                    && !std::fs::symlink_metadata(&item.path).is_ok_and(|m| m.is_symlink());
                let rel = item.path.strip_prefix(root).unwrap_or(&item.path);
                item.name = rel
                    .iter()
                    .map(|c| c.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                let path = item.path.clone();
                out.push((lower, item));
                if enter {
                    walk(root, &path, depth + 1, out);
                }
            }
        }
        let mut entries = Vec::new();
        walk(root, root, 0, &mut entries);
        Self { entries }
    }

    /// Items whose file name contains `query` (ignoring case), at most
    /// `limit` of them, plus the total number of matches.
    pub fn search(&self, query: &str, limit: usize) -> (Vec<Item>, usize) {
        let q = query.to_lowercase();
        let mut found = Vec::new();
        let mut total = 0;
        for (name, item) in &self.entries {
            if name.contains(&q) {
                total += 1;
                if found.len() < limit {
                    found.push(item.clone());
                }
            }
        }
        (found, total)
    }
}

/// Drive roots, shown when going "up" from a drive root on Windows.
#[cfg(windows)]
pub fn list_drives() -> Vec<Item> {
    (b'A'..=b'Z')
        .map(|c| format!("{}:\\", c as char))
        .filter(|d| Path::new(d).exists())
        .map(|d| Item {
            name: d.clone(),
            path: PathBuf::from(d),
            kind: Kind::Dir,
        })
        .collect()
}

#[cfg(not(windows))]
pub fn list_drives() -> Vec<Item> {
    Vec::new()
}

/// Case-insensitive comparison that orders digit runs numerically,
/// so "Track 2" sorts before "Track 10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut a = a.chars().peekable();
    let mut b = b.chars().peekable();
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural() {
        let mut v = vec!["Track 10", "track 2", "Track 1", "a", "B", "track 02b"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            v,
            vec!["a", "B", "Track 1", "track 2", "track 02b", "Track 10"]
        );
    }

    #[test]
    fn index_search() {
        let root = std::env::temp_dir().join(format!("rfm_index_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["Beatles/Abbey Road", "Kinks", ".hidden"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in [
            "Beatles/Abbey Road/01 Come Together.mp3",
            "Beatles/Abbey Road/cover.jpg",
            "Kinks/Lola.flac",
            "beat it.mp3",
            ".hidden/beat.mp3",
        ] {
            std::fs::write(root.join(f), "").unwrap();
        }
        let idx = Index::build(&root);
        let names = |q, limit| {
            let (items, total) = idx.search(q, limit);
            (items.into_iter().map(|i| i.name).collect::<Vec<_>>(), total)
        };
        assert_eq!(
            names("BEAT", 10),
            (vec!["Beatles".into(), "beat it.mp3".into()], 2)
        );
        assert_eq!(names("beat", 1), (vec!["Beatles".into()], 2));
        assert_eq!(
            names("e t", 10),
            (vec!["Beatles/Abbey Road/01 Come Together.mp3".into()], 1)
        );
        // Only file names match, not the folders above them.
        assert_eq!(names("kinks/", 10).1, 0);
        assert_eq!(names("cover", 10).1, 0);
        let _ = std::fs::remove_dir_all(&root);
    }
}
