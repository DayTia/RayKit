//! Explicit, bounded, local scene history. Loading history never opens a scene.
use std::path::{Path, PathBuf};

const MAX: usize = 12;
const MAGIC: &str = "RayKit recent scenes v1";
const MAX_PATH_BYTES: usize = 2048;

#[derive(Default)]
pub struct RecentScenes {
    pub entries: Vec<String>,
    pub error: Option<String>,
    path: Option<PathBuf>,
    snapshot: Option<Vec<u8>>,
}

fn valid(scene: &str) -> bool {
    let path = Path::new(scene);
    scene.len() <= MAX_PATH_BYTES
        && path.is_absolute()
        && !scene.chars().any(char::is_control)
        && !scene.starts_with(r"\\")
        && !scene.starts_with("//")
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("vrscene"))
}

impl RecentScenes {
    pub fn load(path: Option<PathBuf>) -> Self {
        let mut history = Self {
            path,
            ..Self::default()
        };
        let Some(path) = history.path.as_deref() else {
            return history;
        };
        match crate::presets::read(path).and_then(|bytes| {
            let entries = bytes
                .as_deref()
                .map(decode)
                .transpose()?
                .unwrap_or_default();
            Ok((bytes, entries))
        }) {
            Ok((snapshot, entries)) => {
                history.snapshot = snapshot;
                history.entries = entries;
            }
            Err(error) => history.error = Some(format!("Recent scenes could not be read: {error}")),
        }
        history
    }

    pub fn remember(&mut self, scene: &Path) {
        let Some(scene) = scene.to_str().filter(|scene| valid(scene)) else {
            return;
        };
        if self.entries.first().is_some_and(|current| current == scene) {
            return;
        }
        let mut entries = self.entries.clone();
        entries.retain(|old| old != scene);
        entries.insert(0, scene.to_owned());
        entries.truncate(MAX);
        self.save(entries);
    }

    pub fn remove(&mut self, index: usize) {
        let mut entries = self.entries.clone();
        if index < entries.len() {
            entries.remove(index);
            self.save(entries);
        }
    }

    pub fn clear(&mut self) {
        if !self.entries.is_empty() {
            self.save(Vec::new());
        }
    }

    fn save(&mut self, entries: Vec<String>) {
        self.entries = entries;
        let Some(path) = self.path.as_deref() else {
            return;
        };
        if self.error.is_some() {
            return;
        }
        let bytes = format!("{MAGIC}\n{}\n", self.entries.join("\n")).into_bytes();
        match crate::presets::save_bytes(path, self.snapshot.as_deref(), &bytes) {
            Ok(()) => self.snapshot = Some(bytes),
            Err(error) => {
                self.error = Some(format!(
                    "Recent scenes were changed in memory only: {error}"
                ))
            }
        }
    }
}

fn decode(bytes: &[u8]) -> Result<Vec<String>, String> {
    let text = std::str::from_utf8(bytes).map_err(|err| err.to_string())?;
    let mut lines = text.lines();
    if lines.next() != Some(MAGIC) {
        return Err("Unrecognized history file.".into());
    }
    let mut entries: Vec<String> = Vec::new();
    let mut lines = lines.peekable();
    while let Some(scene) = lines.next() {
        if scene.is_empty() && entries.is_empty() && lines.peek().is_none() {
            return Ok(entries);
        }
        if entries.len() == MAX || !valid(scene) || entries.iter().any(|entry| entry == scene) {
            return Err("Invalid scene history entry.".into());
        }
        entries.push(scene.to_owned());
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persistence_removes_saved_paths_without_touching_sources() {
        let dir = std::env::temp_dir().join(format!(
            "raykit-history-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let history = dir.join("history.txt");
        let recent = dir.join("test.vrscene");
        std::fs::write(&recent, b"keep").unwrap();
        let mut store = RecentScenes::load(Some(history.clone()));
        store.remember(&recent);
        assert_eq!(
            RecentScenes::load(Some(history.clone())).entries,
            store.entries
        );
        store.clear();
        assert!(RecentScenes::load(Some(history)).entries.is_empty());
        assert_eq!(std::fs::read(&recent).unwrap(), b"keep");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_remembers_absolute_scene_paths_and_stays_bounded() {
        let mut store = RecentScenes::default();
        store.remember(Path::new("relative.vrscene"));
        store.remember(Path::new(r"\\server\share\remote.vrscene"));
        assert!(store.entries.is_empty());
        let root = std::env::temp_dir();
        for i in 0..20 {
            store.remember(&root.join(format!("not-on-disk-{i}.vrscene")));
        }
        assert_eq!(store.entries.len(), MAX);
        assert!(store.entries[0].ends_with("not-on-disk-19.vrscene"));
        store.remember(&root.join("not-on-disk-15.vrscene"));
        assert!(store.entries[0].ends_with("not-on-disk-15.vrscene"));
        store.remove(0);
        assert_eq!(store.entries.len(), MAX - 1);
        store.clear();
        assert!(store.entries.is_empty());
    }
}
