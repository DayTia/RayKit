//! Explicit opt-in for the V-Ray Standalone CLI profiler verified on 7.40.05/06.
use std::{
    ffi::OsString,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

const MAX_TRACE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderProfiler {
    #[default]
    Off,
    System,
    All,
}

impl RenderProfiler {
    pub(crate) fn flag(self) -> &'static str {
        match self {
            Self::Off => "-profilerMode=0",
            Self::System => "-profilerMode=3",
            Self::All => "-profilerMode=2",
        }
    }
}

pub(super) fn destination(exr: &Path) -> PathBuf {
    exr.with_extension("profile.json")
}

pub(super) fn output_flag(directory: &Path) -> OsString {
    let mut flag = OsString::from("-profilerOutputDir=");
    flag.push(directory.as_os_str());
    flag
}

/// Accept only an ordinary, bounded file matching the V-Ray trace envelope.
/// The original JSON is passed through opaquely; no HTML is retained or opened.
pub(super) fn trace(directory: &Path) -> Result<PathBuf, String> {
    if !fs::symlink_metadata(directory).is_ok_and(|m| m.is_dir()) {
        return Err("No isolated profiler directory was found.".into());
    }
    let scan_error = |_| "Could not inspect the isolated profiler output.".to_owned();
    let mut candidate = None;
    for (index, entry) in fs::read_dir(directory).map_err(scan_error)?.enumerate() {
        if index >= 32 {
            return Err("The profiler output contained too many files.".into());
        }
        let entry = entry.map_err(scan_error)?;
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            if !path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("vray_profiler_"))
            {
                continue;
            }
            if candidate.replace(path).is_some() {
                return Err("V-Ray produced more than one profile trace.".into());
            }
        }
    }
    let path = candidate.ok_or("V-Ray did not produce a JSON profile trace.")?;
    if !fs::symlink_metadata(&path)
        .is_ok_and(|m| m.is_file() && (1..=MAX_TRACE_BYTES).contains(&m.len()))
    {
        return Err("The profile trace was not a regular file within the 32 MiB limit.".into());
    }
    let mut body = String::new();
    File::open(&path)
        .and_then(|file| file.take(MAX_TRACE_BYTES + 1).read_to_string(&mut body))
        .map_err(|_| "Could not read the profile trace as UTF-8.")?;
    let trimmed = body.trim_start_matches('\u{feff}').trim();
    if body.len() as u64 > MAX_TRACE_BYTES
        || !trimmed.starts_with('{')
        || !trimmed.ends_with('}')
        || !trimmed.contains("\"product\"")
        || !trimmed.contains("\"traceEvents\"")
    {
        return Err("V-Ray did not produce a recognized JSON trace envelope.".into());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_one_trace_and_rejects_ambiguous_or_unrecognized_artifacts() {
        let root = std::env::temp_dir().join(format!(
            "raykit-profiler-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        fs::create_dir(&root).unwrap();
        let html = root.join("vray_profiler_1.html");
        let trace1 = root.join("vray_profiler_1.json");
        let trace2 = root.join("vray_profiler_2.json");
        fs::write(&html, "<script>doNotOpen()</script>").unwrap();
        assert!(trace(&root).unwrap_err().contains("did not produce"));
        fs::write(&trace1, "{}").unwrap();
        assert!(trace(&root).unwrap_err().contains("trace envelope"));
        let fixture = r#"{"product":{"name":"V-Ray"},"traceEvents":[]}"#;
        fs::write(&trace1, fixture).unwrap();
        assert_eq!(trace(&root).unwrap(), trace1);
        fs::write(&trace2, fixture).unwrap();
        assert!(trace(&root).unwrap_err().contains("more than one"));
        for file in [&html, &trace1, &trace2] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }
}
