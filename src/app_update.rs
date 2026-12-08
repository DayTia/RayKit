use serde_json::Value;

const REPO: &str = "DayTia/RayKit";
const MAX_EXE: u64 = 100 * 1024 * 1024;
pub const RELEASES: &str = "https://github.com/DayTia/RayKit/releases";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const PORTABLE: bool = cfg!(feature = "standalone-portable");

#[derive(Clone, Debug)]
pub struct Offer {
    pub version: String,
    name: String,
    id: u64,
    size: u64,
    hash: String,
}

fn version(s: &str) -> Option<[u32; 3]> {
    let mut parts = s.split('.');
    let mut out = [0; 3];
    for v in &mut out {
        let p = parts.next()?;
        if p.is_empty()
            || !p.bytes().all(|c| c.is_ascii_digit())
            || (p.len() > 1 && p.starts_with('0'))
        {
            return None;
        }
        *v = p.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

fn select(releases: &Value, current: &str, portable: bool) -> Result<Option<Offer>, String> {
    let current = version(current).ok_or("Unknown current version")?;
    let list = releases.as_array().ok_or("Unexpected GitHub response")?;
    // RayKit is in prerelease: vX.Y.Z prereleases are eligible. Drafts and
    // experimental suffixes are never offered.
    let newest = list
        .iter()
        .filter(|r| r["draft"].as_bool() == Some(false))
        .filter_map(|r| {
            let label = r["tag_name"].as_str()?.strip_prefix('v')?;
            Some((version(label)?, label, r))
        })
        .filter(|(v, _, _)| *v > current)
        .max_by_key(|(v, _, _)| *v);
    let Some((_, label, release)) = newest else {
        return Ok(None);
    };
    let kind = if portable { "Portable" } else { "Setup" };
    let name = format!("RayKit-{label}-{kind}-x64.exe");
    let url = format!("{RELEASES}/download/v{label}/{name}");
    let assets = release["assets"]
        .as_array()
        .ok_or("Release assets are unavailable")?;
    let mut matches = assets.iter().filter(|a| a["name"].as_str() == Some(&name));
    let a = matches
        .next()
        .ok_or("The newest release has no matching Windows x64 package")?;
    if matches.next().is_some()
        || a["browser_download_url"].as_str() != Some(&url)
        || a["state"].as_str() != Some("uploaded")
    {
        return Err("Invalid release asset metadata".into());
    }
    let id = a["id"]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or("Invalid asset ID")?;
    let size = a["size"]
        .as_u64()
        .filter(|s| (1..=MAX_EXE).contains(s))
        .ok_or("Invalid asset size")?;
    let hash = a["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("GitHub did not provide a valid SHA-256")?
        .to_ascii_lowercase();
    Ok(Some(Offer {
        version: label.into(),
        name,
        id,
        size,
        hash,
    }))
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        env, fs,
        io::{Read, Write},
        os::windows::process::CommandExt,
        path::{Path, PathBuf},
        process::{Command, Stdio},
        time::{SystemTime, UNIX_EPOCH},
    };

    fn system(exe: &str) -> Result<Command, String> {
        let root = env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or("Windows system directory is unavailable")?;
        let mut cmd = Command::new(root.join("System32").join(exe));
        cmd.creation_flags(0x08000000);
        Ok(cmd)
    }

    fn token() -> Result<Option<String>, String> {
        #[cfg(test)]
        if let Ok(token) = env::var("RAYKIT_GITHUB_TOKEN") {
            return valid_token(token).map(Some);
        }
        use windows_sys::Win32::{
            Foundation::ERROR_NOT_FOUND,
            Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC},
        };
        let name: Vec<u16> = "RayKit.GitHub.Read".encode_utf16().chain(Some(0)).collect();
        let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
        // Credential Manager owns the returned allocation until CredFree.
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
            return if std::io::Error::last_os_error().raw_os_error() == Some(ERROR_NOT_FOUND as i32)
            {
                Ok(None)
            } else {
                Err(
                    "Could not read the RayKit GitHub credential from Windows Credential Manager."
                        .into(),
                )
            };
        }
        if credential.is_null() {
            return Err("Windows did not return the RayKit GitHub credential.".into());
        }
        let result = unsafe {
            let record = &*credential;
            let len = record.CredentialBlobSize as usize;
            let result =
                if (16..=1024).contains(&len) && len % 2 == 0 && !record.CredentialBlob.is_null() {
                    let bytes = std::slice::from_raw_parts(record.CredentialBlob, len);
                    let wide: Vec<u16> = bytes
                        .chunks_exact(2)
                        .map(|p| u16::from_le_bytes([p[0], p[1]]))
                        .collect();
                    String::from_utf16(&wide)
                        .map_err(|_| "Invalid RayKit GitHub credential".to_owned())
                        .and_then(|s| valid_token(s.trim_end_matches('\0').to_owned()))
                } else {
                    Err("Invalid RayKit GitHub credential".into())
                };
            CredFree(credential.cast());
            result
        };
        result.map(Some)
    }

    fn valid_token(token: String) -> Result<String, String> {
        if (8..=512).contains(&token.len())
            && token
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            Ok(token)
        } else {
            Err("Use a read-only GitHub token for RayKit.".into())
        }
    }

    // No automatic redirects: the bearer goes only to the fixed GitHub API.
    // Signed CDN URLs are fetched separately without credentials.
    fn trusted_cdn(url: &str) -> bool {
        !url.bytes()
            .any(|b| b.is_ascii_control() || b == b' ' || b == b'\\')
            && [
                "release-assets.githubusercontent.com",
                "objects.githubusercontent.com",
                "github-releases.githubusercontent.com",
            ]
            .iter()
            .any(|host| url.starts_with(&format!("https://{host}/")))
    }

    fn request(
        url: &str,
        accept: &str,
        token: Option<&str>,
        limit: u64,
        destination: &Path,
    ) -> Result<(u16, String), String> {
        let mut cmd = system("curl.exe")?;
        cmd.args([
            "-q",
            "--globoff",
            "--silent",
            "--proto",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "120",
            "--max-filesize",
            &limit.to_string(),
            "--user-agent",
            "RayKit-Updater",
            "--header",
            &format!("Accept: {accept}"),
            "--write-out",
            "%{http_code}\n%{redirect_url}",
            "--output",
        ])
        .arg(destination)
        .arg("--url")
        .arg(url)
        .env_remove("RAYKIT_GITHUB_TOKEN")
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
        if token.is_some() {
            cmd.args(["--config", "-"]).stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = cmd
            .spawn()
            .map_err(|_| "Could not launch Windows HTTPS client")?;
        if let Some(t) = token {
            let sent = child.stdin.take().is_some_and(|mut input| {
                writeln!(input, "header = \"Authorization: Bearer {}\"", t).is_ok()
            });
            if !sent {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Could not authenticate to GitHub".into());
            }
        }
        let output = child
            .wait_with_output()
            .map_err(|_| "GitHub request interrupted")?;
        if !output.status.success() {
            return Err("GitHub request failed or exceeded its limit".into());
        }
        let out = String::from_utf8(output.stdout).map_err(|_| "Invalid HTTPS status")?;
        let (code, redirect) = out.split_once('\n').ok_or("Missing HTTPS status")?;
        Ok((
            code.parse().map_err(|_| "Invalid HTTPS status")?,
            redirect.into(),
        ))
    }

    struct Stage(PathBuf);
    impl Stage {
        fn new() -> Result<Self, String> {
            let base = env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .ok_or("Local app data is unavailable")?
                .join("RayKit")
                .join("Updates");
            fs::create_dir_all(&base).map_err(|_| "Could not create the update cache")?;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| "Invalid clock")?;
            let path = base.join(format!("{}-{}", std::process::id(), now.as_nanos()));
            fs::create_dir(&path)
                .map_err(|_| "Could not create a private update staging folder")?;
            Ok(Self(path))
        }
    }
    impl Drop for Stage {
        fn drop(&mut self) {
            if !self.0.as_os_str().is_empty() {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    pub(super) fn check(current: &str, portable: bool) -> Result<Option<Offer>, String> {
        let stage = Stage::new()?;
        let file = stage.0.join("releases.json");
        let token = token()?;
        let (code, _) = request(
            &format!("https://api.github.com/repos/{REPO}/releases?per_page=30"),
            "application/vnd.github+json",
            token.as_deref(),
            2 * 1024 * 1024,
            &file,
        )?;
        if code == 404 && token.is_none() {
            return Err("RayKit is private. Add RayKit.GitHub.Read in Windows Credential Manager, or open Releases in your browser.".into());
        }
        if code != 200 {
            return Err(format!(
                "GitHub returned HTTP {code}. Check repository access and try again."
            ));
        }
        let mut json = Vec::new();
        fs::File::open(&file)
            .and_then(|f| f.take(2 * 1024 * 1024 + 1).read_to_end(&mut json))
            .map_err(|_| "Could not read the release list")?;
        if json.len() > 2 * 1024 * 1024 {
            return Err("Release list is too large".into());
        }
        let releases = serde_json::from_slice(&json).map_err(|_| "Invalid GitHub release list")?;
        select(&releases, current, portable)
    }

    pub(super) fn verify(path: &Path, size: u64, expected_hash: &str) -> Result<(), String> {
        if fs::metadata(path).map(|m| m.len()).ok() != Some(size) {
            return Err("Download size does not match the release".into());
        }
        let output = system(r"WindowsPowerShell\v1.0\powershell.exe")?
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "$ErrorActionPreference='Stop'; (Get-FileHash -LiteralPath $env:RAYKIT_UPDATE_PATH -Algorithm SHA256).Hash"])
            .env("RAYKIT_UPDATE_PATH", path).env_remove("RAYKIT_GITHUB_TOKEN").output()
            .map_err(|_| "Could not verify package SHA-256")?;
        if !output.status.success()
            || !String::from_utf8_lossy(&output.stdout)
                .trim()
                .eq_ignore_ascii_case(expected_hash)
        {
            return Err("SHA-256 mismatch. Package rejected.".into());
        }
        Ok(())
    }

    pub(super) fn download(offer: &Offer) -> Result<PathBuf, String> {
        let mut stage = Stage::new()?;
        let pending = stage.0.join("download.part");
        let asset = format!(
            "https://api.github.com/repos/{REPO}/releases/assets/{}",
            offer.id
        );
        let token = token()?;
        let (mut status, redirect) = request(
            &asset,
            "application/octet-stream",
            token.as_deref(),
            MAX_EXE,
            &pending,
        )?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if !trusted_cdn(&redirect) {
                return Err("Untrusted GitHub asset redirect".into());
            }
            // Accept is not necessary on the signed GitHub asset URL.
            (status, _) = request(&redirect, "*/*", None, MAX_EXE, &pending)?;
        }
        if status != 200 {
            return Err(format!("GitHub package download failed (HTTP {status})"));
        }
        verify(&pending, offer.size, &offer.hash)?;
        let file = stage.0.join(&offer.name);
        fs::rename(&pending, &file).map_err(|_| "Could not finish staging the verified package")?;
        stage.0 = PathBuf::new();
        Ok(file)
    }

    pub(super) fn launch(offer: &Offer, p: &Path) -> Result<(), String> {
        verify(p, offer.size, &offer.hash)?;
        if PORTABLE {
            let parent = p.parent().ok_or("Update folder is unavailable")?;
            Command::new(
                env::var_os("SystemRoot")
                    .map(PathBuf::from)
                    .ok_or("Windows system directory is unavailable")?
                    .join("explorer.exe"),
            )
            .arg(parent)
            .spawn()
            .map_err(|_| "Could not open the verified download folder")?;
        } else {
            Command::new(p)
                .env_remove("RAYKIT_GITHUB_TOKEN")
                .spawn()
                .map_err(|_| "Could not open RayKit Setup")?;
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn redirect_requires_exact_cdn_origin() {
            assert!(trusted_cdn(
                "https://release-assets.githubusercontent.com/path?token=x"
            ));
            for url in [
                "http://release-assets.githubusercontent.com/path",
                "https://release-assets.githubusercontent.com.evil.test/path",
                "https://release-assets.githubusercontent.com@evil.test/path",
                "https://objects.githubusercontent.com:443/path",
            ] {
                assert!(!trusted_cdn(url));
            }
        }
        #[test]
        #[ignore = "Requires read-only private release access on Windows"]
        fn github_private_release_download() {
            let opt = check("0.6.0", false).unwrap().unwrap();
            let file = download(&opt).unwrap();
            verify(&file, opt.size, &opt.hash).unwrap();
            assert!(verify(&file, opt.size, &"0".repeat(64)).is_err());
            fs::remove_dir_all(file.parent().unwrap()).unwrap();
        }
    }
}

#[cfg(windows)]
pub mod ui {
    use super::*;
    use eframe::egui::Context;
    use std::{
        path::PathBuf,
        sync::mpsc::{self, Receiver, TryRecvError},
        time::{Duration, Instant},
    };

    pub enum State {
        Idle,
        Checking(Receiver<Result<Option<Offer>, String>>),
        Current,
        Available(Offer),
        Downloading(Receiver<Result<PathBuf, String>>, Offer),
        Ready(PathBuf, Offer),
        Error(String),
    }
    pub struct Updater {
        pub state: State,
        initial: Option<Instant>,
    }
    impl Default for Updater {
        fn default() -> Self {
            Self {
                state: State::Idle,
                initial: (!cfg!(test) && std::env::var_os("RAYKIT_NO_AUTO_UPDATE").is_none())
                    .then(Instant::now),
            }
        }
    }
    impl Updater {
        pub fn check(&mut self, ctx: &Context) {
            self.initial = None;
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(windows::check(CURRENT, PORTABLE));
                ctx.request_repaint();
            });
            self.state = State::Checking(rx);
        }
        pub fn fetch(&mut self, offer: Offer, ctx: &Context) {
            let (tx, rx) = mpsc::channel();
            let asset = offer.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(windows::download(&asset));
                ctx.request_repaint();
            });
            self.state = State::Downloading(rx, offer);
        }
        pub fn launch(&mut self, file: &std::path::Path, offer: &Offer) -> bool {
            match windows::launch(offer, file) {
                Ok(()) => !PORTABLE,
                Err(error) => {
                    self.state = State::Error(error);
                    false
                }
            }
        }
        pub fn tick(&mut self, ctx: &Context) {
            if let Some(start) = self.initial {
                let wait = Duration::from_secs(3);
                if start.elapsed() >= wait {
                    self.check(ctx);
                } else {
                    ctx.request_repaint_after(wait.saturating_sub(start.elapsed()));
                }
            }
            let next = match &self.state {
                State::Checking(rx) => match rx.try_recv() {
                    Ok(Ok(Some(asset))) => Some(State::Available(asset)),
                    Ok(Ok(None)) => Some(State::Current),
                    Ok(Err(error)) => Some(State::Error(error)),
                    Err(TryRecvError::Disconnected) => {
                        Some(State::Error("Update check interrupted".into()))
                    }
                    Err(TryRecvError::Empty) => None,
                },
                State::Downloading(rx, asset) => match rx.try_recv() {
                    Ok(Ok(file)) => Some(State::Ready(file, asset.clone())),
                    Ok(Err(error)) => Some(State::Error(error)),
                    Err(TryRecvError::Disconnected) => {
                        Some(State::Error("Download interrupted".into()))
                    }
                    Err(TryRecvError::Empty) => None,
                },
                _ => None,
            };
            if let Some(state) = next {
                self.state = state;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str, kind: &str) -> Value {
        let name = format!("RayKit-{}-{kind}-x64.exe", &tag[1..]);
        json!({"tag_name":tag,"draft":false,"prerelease":true,"assets":[{
            "name":name, "id":54, "size":4096, "state":"uploaded",
            "browser_download_url":format!("{RELEASES}/download/{tag}/{name}"),
            "digest":format!("sha256:{}", "a".repeat(64))
        }]})
    }

    #[test]
    fn selects_numerically_newest_published_prerelease() {
        let mut draft = release("v0.8.0", "Setup");
        draft["draft"] = json!(true);
        let entries = json!([
            release("v0.7.2", "Setup"),
            release("v0.7.10", "Setup"),
            draft,
            release("v0.9.0-preview.1", "Setup")
        ]);
        let offer = select(&entries, "0.7.1", false).unwrap().unwrap();
        assert_eq!(offer.version, "0.7.10");
        assert_eq!((offer.id, offer.size, offer.hash.len()), (54, 4096, 64));
        assert!(select(&entries, "0.7.10", false).unwrap().is_none());
    }
    #[test]
    fn rejects_missing_digest_wrong_edition_or_host_duplicates_and_oversize() {
        let valid = release("v0.7.2", "Portable");
        assert!(select(&json!([valid.clone()]), "0.7.1", true)
            .unwrap()
            .unwrap()
            .name
            .contains("Portable"));
        assert!(select(&json!([valid.clone()]), "0.7.1", false).is_err());
        for (key, value) in [
            ("digest", json!(null)),
            ("state", json!("new")),
            (
                "browser_download_url",
                json!("https://other.test/setup.exe"),
            ),
            ("size", json!(MAX_EXE + 1)),
        ] {
            let mut bad = valid.clone();
            bad["assets"][0][key] = value;
            assert!(select(&json!([bad]), "0.7.1", true).is_err(), "{key}");
        }
        let mut duplicate = valid.clone();
        duplicate["assets"] = json!([valid["assets"][0].clone(), valid["assets"][0].clone()]);
        assert!(select(&json!([duplicate]), "0.7.1", true).is_err());
    }
}
