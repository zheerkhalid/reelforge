//! Remembers the marked parts of the files opened in Cut, so opening another
//! file, closing the window or a crash does not lose the work. Kept on this
//! PC only, next to the settings; the newest files push out the oldest.

use crate::cut::Segment;
use crate::ops::same_file;
use crate::settings;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Files remembered at most.
const MOST: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub path: PathBuf,
    /// Size of the file when its parts were marked: another file under the
    /// same name does not get them.
    pub size: u64,
    pub parts: Vec<Segment>,
    /// "Cut marked parts out" instead of keeping them.
    #[serde(default)]
    pub remove: bool,
}

/// Newest last.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub files: Vec<Entry>,
}

impl Memory {
    pub fn load(dir: &Path) -> Memory {
        settings::read_json(&dir.join("parts.json")).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) {
        settings::write_json(&dir.join("parts.json"), self);
    }

    /// The parts marked last time in this very file, kept inside its length.
    pub fn find(&self, path: &Path, size: u64, duration: f64) -> Option<Entry> {
        let mut e = self.files.iter().rev().find(|e| same_file(&e.path, path) && e.size == size)?.clone();
        e.parts.retain(|p| p.start.is_finite() && p.end.is_finite() && p.start >= 0.0 && p.start < duration);
        for p in e.parts.iter_mut() {
            p.end = p.end.min(duration);
        }
        e.parts.retain(|p| p.len() >= crate::cut::MIN_LEN);
        (!e.parts.is_empty()).then_some(e)
    }

    /// Stores (or, without parts, forgets) a file.
    pub fn put(&mut self, e: Entry) {
        self.files.retain(|x| !same_file(&x.path, &e.path));
        if !e.parts.is_empty() {
            self.files.push(e);
        }
        let extra = self.files.len().saturating_sub(MOST);
        self.files.drain(..extra);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, size: u64, spans: &[(f64, f64)]) -> Entry {
        Entry { path: path.into(), size, parts: spans.iter().map(|(a, b)| Segment::new(*a, *b, "x")).collect(), remove: false }
    }

    #[test]
    fn parts_come_back_for_the_same_file_only() {
        let dir = crate::cut::test_dir("memory");
        let _ = std::fs::remove_dir_all(&dir);
        let mut m = Memory::load(&dir);
        assert!(m.files.is_empty());
        m.put(entry("C:/v/فیلم.mkv", 100, &[(1.0, 2.0), (8.0, 20.0), (30.0, 40.0)]));
        m.save(&dir);
        let mut m = Memory::load(&dir);
        let e = m.find(Path::new("c:\\V\\فیلم.mkv"), 100, 10.0).unwrap();
        assert_eq!(e.parts.iter().map(|p| (p.start, p.end)).collect::<Vec<_>>(), vec![(1.0, 2.0), (8.0, 10.0)], "kept inside the file");
        assert!(m.find(Path::new("C:/v/فیلم.mkv"), 101, 10.0).is_none(), "another file under the same name");
        // Clearing the list forgets the file.
        m.put(entry("C:/v/فیلم.mkv", 100, &[]));
        assert!(m.files.is_empty());
        for i in 0..MOST + 5 {
            m.put(entry(&format!("f{i}"), 1, &[(0.0, 1.0)]));
        }
        assert_eq!((m.files.len(), m.files[0].path.as_path()), (MOST, Path::new("f5")));
    }
}
