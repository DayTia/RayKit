//! Small, scoped local preferences. Presets cannot grant scene trust or VFB permission.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_FILE: u64 = 32768;
const MAX_ENTRIES: usize = 32;
const MAGIC: &str = "RayKit render presets v1";
static NEXT: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Preset {
    pub name: String,
    pub frame: u32,
    pub vfb: bool,
    pub auto_output: bool,
}

pub struct Store {
    pub entries: Vec<Preset>,
    pub warning: Option<String>,
    path: Option<PathBuf>,
    snapshot: Option<Vec<u8>>,
}

impl Store {
    pub fn load(path: Option<PathBuf>) -> Self {
        let mut store = Self {
            entries: Vec::new(),
            warning: None,
            path,
            snapshot: None,
        };
        let Some(path) = &store.path else {
            store.warning =
                Some("No user settings directory is available. Presets are unavailable.".into());
            return store;
        };
        match read(path).and_then(|bytes| {
            let entries = bytes
                .as_deref()
                .map(decode)
                .transpose()?
                .unwrap_or_default();
            Ok((bytes, entries))
        }) {
            Ok((bytes, entries)) => {
                store.entries = entries;
                store.snapshot = bytes;
            }
            Err(err) => {
                store.warning = Some(format!(
                    "Saved presets could not be read. RayKit will not overwrite them: {err}"
                ))
            }
        }
        store
    }

    pub fn upsert(&mut self, mut preset: Preset) -> Result<(), String> {
        preset.name = preset.name.trim().to_owned();
        preset.vfb = false;
        check(&preset)?;
        let mut entries = self.entries.clone();
        if let Some(i) = entries
            .iter()
            .position(|x| equivalent(&x.name, &preset.name))
        {
            entries[i] = preset;
        } else {
            if entries.len() >= MAX_ENTRIES {
                return Err("RayKit keeps up to 32 render presets.".into());
            }
            entries.push(preset);
        }
        self.save(entries)
    }

    pub fn remove(&mut self, name: &str) -> Result<(), String> {
        let mut entries = self.entries.clone();
        entries.retain(|entry| !equivalent(&entry.name, name));
        if entries.len() == self.entries.len() {
            return Err("That preset no longer exists.".into());
        }
        self.save(entries)
    }

    fn save(&mut self, entries: Vec<Preset>) -> Result<(), String> {
        if let Some(warning) = &self.warning {
            return Err(warning.clone());
        }
        let path = self
            .path
            .as_ref()
            .ok_or("No user settings directory is available.")?;
        let bytes = encode(&entries);
        save_bytes(path, self.snapshot.as_deref(), &bytes)?;
        self.entries = entries;
        self.snapshot = Some(bytes);
        Ok(())
    }
}

pub(crate) fn save_bytes(path: &Path, expected: Option<&[u8]>, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("No parent settings directory.")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .ok_or("Missing settings filename.")?
        .to_string_lossy();
    let lock = parent.join(format!(".{name}.lock"));
    // Use an OS lock, not the existence of the marker, so a crash cannot
    // leave presets permanently locked. The empty marker is never renamed.
    let guard = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)
        .map_err(|e| format!("Can't open the settings lock: {e}"))?;
    guard.try_lock().map_err(|e| {
        format!("Can't lock settings while another RayKit window is saving them: {e}")
    })?;
    if read(path)?.as_deref() != expected {
        return Err(
            "These settings changed in another window. Reopen RayKit before editing them again."
                .into(),
        );
    }
    let temporary = parent.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    let mut temporary = Cleanup::new(temporary, file);
    let writer = temporary.file.as_mut().expect("new temporary file");
    writer
        .write_all(bytes)
        .and_then(|()| writer.sync_all())
        .map_err(|e| e.to_string())?;
    temporary.file.take();
    fs::rename(&temporary.path, path).map_err(|e| e.to_string())?;
    Ok(())
}

struct Cleanup {
    path: PathBuf,
    file: Option<File>,
}
impl Cleanup {
    fn new(path: PathBuf, file: File) -> Self {
        Self {
            path,
            file: Some(file),
        }
    }
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        self.file.take();
        let _ = fs::remove_file(&self.path);
    }
}

pub(crate) fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let f = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut bytes = Vec::new();
    f.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_FILE {
        return Err("Settings file exceeds RayKit's size limit.".into());
    }
    Ok(Some(bytes))
}
fn equivalent(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}
fn check(preset: &Preset) -> Result<(), String> {
    let name = &preset.name;
    if name.trim() != name
        || name.is_empty()
        || name.chars().count() > 48
        || name.chars().any(char::is_control)
    {
        return Err("Enter a name of 1–48 characters without tabs or line breaks.".into());
    }
    if preset.frame > 1_000_000 {
        return Err("Frame must be between 0 and 1,000,000.".into());
    }
    Ok(())
}
fn encode(entries: &[Preset]) -> Vec<u8> {
    let mut text = format!("{MAGIC}\n");
    for entry in entries {
        text.push_str(&format!(
            "{}\t{}\t{}\n",
            entry.name,
            entry.frame,
            u8::from(entry.auto_output)
        ));
    }
    text.into_bytes()
}
fn decode(bytes: &[u8]) -> Result<Vec<Preset>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "Preset file is not UTF-8.")?;
    let mut lines = text.lines();
    if lines.next() != Some(MAGIC) {
        return Err("Unrecognized preset format.".into());
    }
    let mut entries: Vec<Preset> = Vec::new();
    for line in lines {
        if entries.len() >= MAX_ENTRIES {
            return Err("Too many entries.".into());
        }
        let fields = line.split('\t').collect::<Vec<_>>();
        let [name, frame, auto] = fields.as_slice() else {
            return Err("Malformed preset.".into());
        };
        let auto_output = match *auto {
            "0" => false,
            "1" => true,
            _ => return Err("Invalid filename preference.".into()),
        };
        let preset = Preset {
            name: (*name).to_owned(),
            frame: frame.parse().map_err(|_| "Invalid frame.")?,
            vfb: false,
            auto_output,
        };
        check(&preset)?;
        if entries.iter().any(|entry| equivalent(&entry.name, name)) {
            return Err("Duplicate preset name.".into());
        }
        entries.push(preset);
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn path() -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "raykit-presets-fixture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ))
            .join("render.tsv")
    }
    fn sample() -> Preset {
        Preset {
            name: "Ночной кадр".into(),
            frame: 42,
            vfb: true,
            auto_output: true,
        }
    }
    #[test]
    fn persistence_cannot_restore_vfb_or_duplicate_case_insensitively() {
        let p = path();
        let mut store = Store::load(Some(p.clone()));
        store.upsert(sample()).unwrap();
        assert!(!store.entries[0].vfb);
        let mut next = Store::load(Some(p.clone()));
        assert_eq!(next.entries, store.entries);
        let mut edit = sample();
        edit.name = "НОЧНОЙ КАДР".into();
        edit.frame = 22;
        next.upsert(edit).unwrap();
        assert_eq!(next.entries.len(), 1);
        assert_eq!(next.entries[0].frame, 22);
        next.remove("ночной кадр").unwrap();
        assert!(Store::load(Some(p.clone())).entries.is_empty());
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    #[test]
    fn damaged_and_concurrently_changed_data_is_not_overwritten() {
        let p = path();
        let mut a = Store::load(Some(p.clone()));
        let mut b = Store::load(Some(p.clone()));
        a.upsert(sample()).unwrap();
        assert!(b.upsert(sample()).is_err());
        fs::write(&p, b"unexpected payload").unwrap();
        let mut c = Store::load(Some(p.clone()));
        assert!(c.warning.is_some());
        assert!(c.upsert(sample()).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"unexpected payload");
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}
