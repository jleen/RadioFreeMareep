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
}
