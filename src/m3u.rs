//! Playlist model and the path arithmetic behind it. No GUI code here.

use std::io;
use std::path::{Component, Path, PathBuf};

/// File extensions treated as audio. Add a format by adding a line here.
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "ogg", "oga", "opus", "flac", "wav", "m4a", "aac", "wma", "aif", "aiff", "ape", "wv",
    "mka", "mpc",
];

pub const PLAYLIST_EXTENSIONS: &[&str] = &["m3u", "m3u8"];

fn has_ext(path: &Path, exts: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| exts.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

pub fn is_audio(path: &Path) -> bool {
    has_ext(path, AUDIO_EXTENSIONS)
}

pub fn is_playlist(path: &Path) -> bool {
    has_ext(path, PLAYLIST_EXTENSIONS)
}

/// Resolve `.` and `..` lexically, without touching the filesystem.
/// (`canonicalize` would resolve symlinks and add `\\?\` prefixes on Windows.)
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn components_equal(a: &Component, b: &Component) -> bool {
    if cfg!(windows) {
        a.as_os_str().to_string_lossy().to_lowercase()
            == b.as_os_str().to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// Express `target` relative to `base_dir`, using forward slashes.
/// Both must be absolute and normalized. Returns `None` if there is no
/// relative path between them (different drives on Windows).
pub fn relative_path(base_dir: &Path, target: &Path) -> Option<String> {
    if !base_dir.is_absolute() || !target.is_absolute() {
        return None;
    }
    let base: Vec<Component> = base_dir.components().collect();
    let tgt: Vec<Component> = target.components().collect();
    let common = base
        .iter()
        .zip(&tgt)
        .take_while(|(a, b)| components_equal(a, b))
        .count();
    // The first component is the Windows drive/UNC share (or the root on
    // Unix); if even that differs there is no relative path.
    if common == 0 {
        return None;
    }
    let mut parts: Vec<String> = vec!["..".to_string(); base.len() - common];
    parts.extend(
        tgt[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    Some(parts.join("/"))
}

/// One non-comment line of an m3u file.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// The line as written (trimmed).
    pub raw: String,
    /// Absolute, normalized path it refers to; `None` for URLs.
    pub path: Option<PathBuf>,
}

/// Decode file bytes: UTF-8 (with or without BOM), falling back to Latin-1
/// for legacy files rather than mangling them.
pub fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.strip_prefix('\u{feff}').unwrap_or(s).to_string(),
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}

/// Parse m3u text. Relative entries are resolved against `m3u_dir`.
/// Comments (`#...`, including `#EXTINF`) and blank lines are dropped.
pub fn parse(content: &str, m3u_dir: &Path) -> Vec<Line> {
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let path = if l.contains("://") {
                None
            } else {
                let p = PathBuf::from(l.replace('\\', "/"));
                Some(normalize(&if p.is_absolute() {
                    p
                } else {
                    m3u_dir.join(p)
                }))
            };
            Line {
                raw: l.to_string(),
                path,
            }
        })
        .collect()
}

pub fn read_lines(m3u: &Path) -> io::Result<Vec<Line>> {
    let bytes = std::fs::read(m3u)?;
    Ok(parse(&decode(&bytes), &parent_dir(m3u)))
}

fn parent_dir(file: &Path) -> PathBuf {
    file.parent().map(Path::to_path_buf).unwrap_or_default()
}

#[derive(Debug, Clone)]
pub struct Track {
    /// Exactly what gets written to the file.
    pub text: String,
    /// What it points to, for existence checks and tooltips. `None` for URLs.
    pub abs: Option<PathBuf>,
    pub missing: bool,
}

#[derive(Debug, Default)]
pub struct Imported {
    pub tracks: Vec<Track>,
    /// Paths that couldn't be expressed relative to the playlist.
    pub refused: Vec<PathBuf>,
}

#[derive(Debug)]
pub struct Playlist {
    pub path: PathBuf,
    pub tracks: Vec<Track>,
    pub dirty: bool,
}

impl Playlist {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path: normalize(&path),
            tracks: Vec::new(),
            dirty: false,
        }
    }

    pub fn dir(&self) -> PathBuf {
        parent_dir(&self.path)
    }

    /// Load from disk. Entries that can't be made relative (e.g. an
    /// absolute path on another drive, or a URL) are kept verbatim.
    pub fn load(path: PathBuf) -> io::Result<Self> {
        let mut pl = Self::new(path);
        let dir = pl.dir();
        pl.tracks = read_lines(&pl.path)?
            .into_iter()
            .map(|line| match line.path {
                Some(abs) => Track {
                    text: relative_path(&dir, &abs).unwrap_or(line.raw),
                    missing: !abs.exists(),
                    abs: Some(abs),
                },
                None => Track {
                    text: line.raw,
                    abs: None,
                    missing: false,
                },
            })
            .collect();
        Ok(pl)
    }

    pub fn contents(&self) -> String {
        let mut s = String::new();
        for t in &self.tracks {
            s.push_str(&t.text);
            s.push('\n');
        }
        s
    }

    pub fn save(&mut self) -> io::Result<()> {
        let mut tmp = self.path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, self.contents())?;
        std::fs::rename(&tmp, &self.path)?;
        self.dirty = false;
        Ok(())
    }

    /// A track entry for an audio file, or `None` if it can't be relative.
    pub fn track_for(&self, abs: &Path) -> Option<Track> {
        let abs = normalize(abs);
        relative_path(&self.dir(), &abs).map(|text| Track {
            text,
            missing: !abs.exists(),
            abs: Some(abs),
        })
    }

    /// Turn a mix of audio files and m3u files into tracks for this
    /// playlist. m3u contents are copied in, re-relativized. Other paths
    /// (folders, unknown types) are ignored.
    pub fn import(&self, paths: &[PathBuf]) -> io::Result<Imported> {
        let mut out = Imported::default();
        let add = |abs: &Path, out: &mut Imported| match self.track_for(abs) {
            Some(t) => out.tracks.push(t),
            None => out.refused.push(abs.to_path_buf()),
        };
        for p in paths {
            if is_playlist(p) {
                let lines = read_lines(p)
                    .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", p.display())))?;
                for line in lines {
                    match line.path {
                        Some(abs) => add(&abs, &mut out),
                        None => out.tracks.push(Track {
                            text: line.raw,
                            abs: None,
                            missing: false,
                        }),
                    }
                }
            } else if is_audio(p) {
                add(p, &mut out);
            }
        }
        Ok(out)
    }

    /// Move the tracks at `indices` (sorted, unique) so they sit before
    /// position `to` (in pre-move numbering). Returns their new range.
    pub fn move_tracks(&mut self, indices: &[usize], to: usize) -> std::ops::Range<usize> {
        let before = indices.iter().filter(|&&i| i < to).count();
        let mut moved = Vec::with_capacity(indices.len());
        for &i in indices.iter().rev() {
            moved.push(self.tracks.remove(i));
        }
        moved.reverse();
        let at = to - before;
        let n = moved.len();
        let unchanged = at == indices[0] && indices.windows(2).all(|w| w[1] == w[0] + 1);
        self.tracks.splice(at..at, moved);
        if !unchanged {
            self.dirty = true;
        }
        at..at + n
    }

    pub fn insert(&mut self, at: usize, tracks: Vec<Track>) -> std::ops::Range<usize> {
        let at = at.min(self.tracks.len());
        let n = tracks.len();
        self.tracks.splice(at..at, tracks);
        if n > 0 {
            self.dirty = true;
        }
        at..at + n
    }

    pub fn remove(&mut self, indices: &[usize]) {
        for &i in indices.iter().rev() {
            self.tracks.remove(i);
        }
        if !indices.is_empty() {
            self.dirty = true;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn normalizes() {
        assert_eq!(normalize(Path::new("/a/./b/../c")), PathBuf::from("/a/c"));
        assert_eq!(normalize(Path::new("/../a")), PathBuf::from("/a"));
        assert_eq!(normalize(Path::new("../a/..")), PathBuf::from(".."));
    }

    #[test]
    fn relative() {
        let r = |a: &str, b: &str| relative_path(Path::new(a), Path::new(b));
        assert_eq!(r("/m/lists", "/m/lists/a.ogg").unwrap(), "a.ogg");
        assert_eq!(
            r("/m/lists", "/m/albums/x/a.ogg").unwrap(),
            "../albums/x/a.ogg"
        );
        assert_eq!(r("/m/lists/deep", "/m/a.mp3").unwrap(), "../../a.mp3");
        assert_eq!(r("/", "/a b/ü.mp3").unwrap(), "a b/ü.mp3");
        assert_eq!(r("/m", "rel.mp3"), None);
    }

    #[test]
    fn parses() {
        let text = "\u{feff}#EXTM3U\r\n#EXTINF:1,x\r\n../a\\b.mp3\r\n\r\n  c.ogg \n/abs/d.flac\nhttp://x/y\n";
        let lines = parse(&decode(text.as_bytes()), Path::new("/m/l"));
        let paths: Vec<_> = lines.iter().map(|l| l.path.clone()).collect();
        assert_eq!(
            paths,
            vec![
                Some(PathBuf::from("/m/a/b.mp3")),
                Some(PathBuf::from("/m/l/c.ogg")),
                Some(PathBuf::from("/abs/d.flac")),
                None
            ]
        );
        assert_eq!(lines[3].raw, "http://x/y");
    }

    #[test]
    fn latin1_fallback() {
        assert_eq!(decode(b"caf\xe9.mp3"), "café.mp3");
    }

    fn pl(n: usize) -> Playlist {
        let mut p = Playlist::new("/m/p.m3u".into());
        p.tracks = (0..n)
            .map(|i| Track {
                text: i.to_string(),
                abs: None,
                missing: false,
            })
            .collect();
        p
    }

    fn texts(p: &Playlist) -> String {
        p.tracks.iter().map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn moves() {
        let mut p = pl(6);
        assert_eq!(p.move_tracks(&[1, 3], 5), 3..5);
        assert_eq!(texts(&p), "024135");
        let mut p = pl(6);
        assert_eq!(p.move_tracks(&[4, 5], 0), 0..2);
        assert_eq!(texts(&p), "450123");
        let mut p = pl(3);
        p.move_tracks(&[1], 1);
        assert_eq!(texts(&p), "012");
        assert!(!p.dirty);
        p.move_tracks(&[1], 3);
        assert_eq!(texts(&p), "021");
        assert!(p.dirty);
    }

    #[test]
    fn import_and_roundtrip() {
        let root = std::env::temp_dir().join(format!("rfm-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("albums/x")).unwrap();
        std::fs::create_dir_all(root.join("lists")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        std::fs::write(root.join("albums/x/1.ogg"), "").unwrap();
        std::fs::write(
            root.join("other/sub.m3u"),
            "# c\n../albums/x/1.ogg\nnope.mp3\n",
        )
        .unwrap();

        let mut p = Playlist::new(root.join("lists/p.m3u"));
        let imp = p
            .import(&[
                root.join("albums/x/1.ogg"),
                root.join("albums/x"),
                root.join("other/sub.m3u"),
            ])
            .unwrap();
        assert!(imp.refused.is_empty());
        p.insert(0, imp.tracks);
        assert_eq!(
            p.contents(),
            "../albums/x/1.ogg\n../albums/x/1.ogg\n../other/nope.mp3\n"
        );
        assert!(p.tracks[2].missing && !p.tracks[0].missing);
        p.save().unwrap();
        assert!(!p.dirty);
        let q = Playlist::load(root.join("lists/p.m3u")).unwrap();
        assert_eq!(q.contents(), p.contents());
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn relative_windows() {
        let r = |a: &str, b: &str| relative_path(Path::new(a), Path::new(b));
        assert_eq!(
            r(r"D:\Music\lists", r"D:\Music\Albums\x\a.ogg").unwrap(),
            "../Albums/x/a.ogg"
        );
        assert_eq!(
            r(r"d:\music\lists", r"D:\Music\Lists\a.ogg").unwrap(),
            "a.ogg"
        );
        assert_eq!(r(r"D:\Music", r"E:\Music\a.ogg"), None);
        assert_eq!(
            r(r"\\srv\share\l", r"\\srv\share\a\b.mp3").unwrap(),
            "../a/b.mp3"
        );
        assert_eq!(r(r"\\srv\share\l", r"\\srv\other\b.mp3"), None);
    }

    #[test]
    fn parse_windows() {
        let lines = parse("..\\a\\b.mp3\nE:/x/c.ogg\n", Path::new(r"D:\m\l"));
        assert_eq!(lines[0].path, Some(PathBuf::from(r"D:\m\a\b.mp3")));
        assert_eq!(lines[1].path, Some(PathBuf::from(r"E:\x\c.ogg")));
    }
}
