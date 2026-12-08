//! Auto-discovery for coherent V-Ray installations rather than individual EXEs.
//! Metadata is read from disk; nothing is launched to populate this list.
use crate::core::{self, Tool};
use std::{
    collections::HashSet,
    env,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct InstallProfile {
    pub label: String,
    pub root: PathBuf,
    pub version: Option<String>,
    pub tool_count: usize,
}

const TOOLS: [Tool; 6] = [
    Tool::Denoise,
    Tool::Vrimg,
    Tool::Mesh,
    Tool::Tiled,
    Tool::Deep,
    Tool::Render,
];

#[derive(Debug)]
struct Candidate {
    root: PathBuf,
    label: String,
    priority: u8,
}

pub fn catalog() -> Vec<InstallProfile> {
    let mut roots = Vec::new();
    for key in ["VRAY_TOOLS_PATH", "VRAY_BIN"] {
        if let Some(path) = env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            roots.push(Candidate {
                root: path,
                label: format!("V-Ray via {key}"),
                priority: 0,
            });
        }
    }
    #[cfg(windows)]
    windows_candidates(&mut roots);
    #[cfg(not(windows))]
    for path in ["/usr/Chaos", "/opt/Chaos", "/Applications/Chaos"] {
        for root in product_directories(Path::new(path)) {
            let label = root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            roots.push(Candidate {
                root,
                label,
                priority: 3,
            });
        }
    }
    profiles(roots)
}

fn product_directories(path: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(path)
        .ok()
        .into_iter()
        .flatten()
        .take(256)
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|e| e.path())
}

fn profiles(mut roots: Vec<Candidate>) -> Vec<InstallProfile> {
    roots.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| b.label.cmp(&a.label))
    });
    let mut seen = HashSet::new();
    roots
        .into_iter()
        .filter(|item| item.root.is_dir() && seen.insert(item.root.clone()))
        .take(48)
        .filter_map(|item| {
            let paths = TOOLS.map(|tool| core::discover(tool, Some(&item.root)));
            let tool_count = paths.iter().filter(|p| p.is_some()).count();
            if tool_count == 0 {
                return None;
            }
            let version = paths[4].as_deref().and_then(product_version);
            Some(InstallProfile {
                label: item.label,
                root: item.root,
                version,
                tool_count,
            })
        })
        .collect()
}

#[cfg(windows)]
fn windows_candidates(roots: &mut Vec<Candidate>) {
    let mut seen = HashSet::new();
    for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        let Some(dir) = env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        else {
            continue;
        };
        if !seen.insert(dir.clone()) {
            continue;
        }
        for host in product_directories(&dir).chain(product_directories(&dir.join("Maxon"))) {
            let name = host.file_name().unwrap_or_default().to_string_lossy();
            let name = name.strip_prefix("Maxon ").unwrap_or(&name);
            if name.to_ascii_lowercase().starts_with("cinema 4d ") {
                let priority = if name == "Cinema 4D 2026" { 1 } else { 2 };
                roots.push(Candidate {
                    root: host.join("plugins").join("V-Ray"),
                    label: format!("V-Ray for {name}"),
                    priority,
                });
            }
        }
        for brand in ["Chaos", "Chaos Group"] {
            let root = dir.join(brand).join("V-Ray");
            let subdirs = product_directories(&root).collect::<Vec<_>>();
            if subdirs.is_empty() || ["bin", "tools"].iter().any(|part| root.join(part).is_dir()) {
                roots.push(Candidate {
                    root: root.clone(),
                    label: format!("{brand} V-Ray"),
                    priority: 4,
                });
            }
            for install in subdirs {
                let label = install
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                if label.eq_ignore_ascii_case("bin") || label.eq_ignore_ascii_case("tools") {
                    continue;
                }
                roots.push(Candidate {
                    root: install,
                    label,
                    priority: 4,
                });
            }
        }
    }
    if let Some(data) = env::var_os("ProgramData")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        for install in product_directories(&data.join("Autodesk").join("ApplicationPlugins")) {
            let name = install.file_name().unwrap_or_default().to_string_lossy();
            if let Some(year) = name
                .to_ascii_lowercase()
                .strip_prefix("vray3dsmax")
                .map(str::to_owned)
            {
                roots.push(Candidate {
                    root: install,
                    label: format!("V-Ray for 3ds Max {year}"),
                    priority: 3,
                });
            }
        }
    }
}

#[cfg(not(windows))]
fn product_version(_: &Path) -> Option<String> {
    None
}

#[cfg(windows)]
fn product_version(path: &Path) -> Option<String> {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt, ptr};
    #[link(name = "Version")]
    unsafe extern "system" {
        fn GetFileVersionInfoSizeW(path: *const u16, handle: *mut u32) -> u32;
        fn GetFileVersionInfoW(
            path: *const u16,
            handle: u32,
            length: u32,
            data: *mut c_void,
        ) -> i32;
        fn VerQueryValueW(
            data: *const c_void,
            block: *const u16,
            buffer: *mut *mut c_void,
            length: *mut u32,
        ) -> i32;
    }
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // Version APIs read the selected PE file from disk and do not execute it.
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), ptr::null_mut()) };
    if !(1..=1_048_576).contains(&size) {
        return None;
    }
    let mut data = vec![0u32; (size as usize).div_ceil(4)];
    if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let allocation_start = data.as_ptr().cast::<u8>() as usize;
    let allocation_end = allocation_start + data.len() * std::mem::size_of::<u32>();
    let owned_range = |p: *mut c_void, byte_count: usize| {
        let p = p as usize;
        p >= allocation_start
            && p.checked_add(byte_count)
                .is_some_and(|end| end <= allocation_end)
    };
    let block = |key: &str| {
        let key: Vec<u16> = key.encode_utf16().chain([0]).collect();
        let mut value = ptr::null_mut();
        let mut length = 0;
        let ok =
            unsafe { VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut value, &mut length) }
                != 0;
        (ok && !value.is_null()).then_some((value, length))
    };
    let mut translations = vec![(0x0409, 0x04b0), (0x0409, 0x04e4)];
    if let Some((address, n)) = block(r"\VarFileInfo\Translation")
        && owned_range(address, n as usize)
    {
        for i in 0..(n / 4).min(32) {
            let p = address.cast::<u16>().wrapping_add(i as usize * 2);
            let pair = unsafe { (p.read_unaligned(), p.wrapping_add(1).read_unaligned()) };
            translations.insert(0, pair);
        }
    }
    for (lang, codepage) in translations {
        if let Some((address, n)) = block(&format!(
            r"\StringFileInfo\{lang:04x}{codepage:04x}\ProductVersion"
        )) {
            if !(1..=512).contains(&n) || !owned_range(address, n as usize * 2) {
                continue;
            }
            let mut words = Vec::with_capacity(n as usize);
            let p = address.cast::<u16>();
            for i in 0..n as usize {
                words.push(unsafe { p.wrapping_add(i).read_unaligned() });
            }
            let s = String::from_utf16_lossy(&words);
            let s = s.trim_matches(char::from(0)).trim();
            if !s.is_empty() {
                return Some(s.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_never_offers_an_installation_without_known_executables() {
        let candidates = vec![Candidate {
            root: PathBuf::from("missing-raykit-install-fixture-772"),
            label: "missing".into(),
            priority: 1,
        }];
        assert!(profiles(candidates).is_empty());
        // Linux and cloud runners usually have no V-Ray; exercise the scan anyway.
        let _ = catalog();
    }
}
