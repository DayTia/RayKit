//! Explicit open-format companion for an opaque V-Ray proxy; no SDK or vendor process.
use super::{Cloud, MAX_BYTES, parse_obj, parse_ply};
use std::{
    ffi::OsString,
    fs::{self, Metadata, OpenOptions},
    io::{self, BufReader},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

fn plain_file(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return false;
        }
    }
    meta.file_type().is_file()
}

pub(super) fn load(proxy: &Path, cancel: &AtomicBool) -> Result<Cloud, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Preview cancelled.".into());
    }
    let name = proxy.file_name().ok_or("The proxy has no filename.")?;
    let parent = proxy
        .parent()
        .ok_or("The proxy has no containing folder.")?;
    let mut candidate = None;
    for (suffix, ply) in [(".preview.ply", true), (".preview.obj", false)] {
        let mut filename = OsString::from(name);
        filename.push(suffix);
        let path = parent.join(filename);
        match fs::symlink_metadata(&path) {
            Ok(meta) if !plain_file(&meta) => {
                return Err(
                    "The proxy companion must be a regular file, not a link or folder.".into(),
                );
            }
            Ok(meta) if meta.len() > MAX_BYTES => {
                return Err("The proxy companion exceeds the 128 MiB preview limit.".into());
            }
            Ok(_) if candidate.is_some() => {
                return Err(
                    "Two proxy companions found. Open the intended PLY or OBJ directly.".into(),
                );
            }
            Ok(_) => candidate = Some((path, ply)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(_) => return Err("Could not check the proxy's companion file.".into()),
        }
    }
    let (path, ply) = candidate.ok_or(
        "No 3D companion found. Open the original PLY or OBJ, or add <proxy>.vrmesh.preview.ply or .obj beside the proxy.",
    )?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(OPEN_REPARSE_POINT);
    }
    let file = options
        .open(path)
        .map_err(|_| "Could not open the proxy companion.")?;
    let opened = file
        .metadata()
        .map_err(|_| "Could not read companion metadata.")?;
    if !plain_file(&opened) || opened.len() > MAX_BYTES {
        return Err("The proxy companion is not a supported regular file.".into());
    }
    let mut reader = BufReader::new(io::Read::take(file, MAX_BYTES + 1));
    let mut mesh = if ply {
        parse_ply(&mut reader, cancel)?
    } else {
        parse_obj(&mut reader, cancel)?
    };
    mesh.proxy_companion = true;
    Ok(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "raykit-proxy-companion-{}-{stamp}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn loads_real_geometry_only_from_an_explicitly_named_companion() {
        let dir = Scratch::new();
        let proxy = dir.0.join("asymmetric model.vrmesh");
        fs::write(&proxy, b"opaque; never parsed").unwrap();
        fs::write(dir.0.join("asymmetric model.obj"), b"unrelated").unwrap();
        let cancelled = AtomicBool::new(false);
        let Err(missing) = load(&proxy, &cancelled) else {
            panic!("implicit sibling must not load")
        };
        assert!(missing.contains("No 3D companion"));
        fs::write(
            dir.0.join("asymmetric model.vrmesh.preview.obj"),
            b"v 0 0 0\nv 2 0 0\nv 0 1 0\nf 1 2 3\n",
        )
        .unwrap();
        let mesh = load(&proxy, &cancelled).unwrap();
        assert!(mesh.proxy_companion);
        assert_eq!(mesh.vertices, 3);
        assert_eq!(mesh.triangles.len(), 1);
        assert_eq!(fs::read(&proxy).unwrap(), b"opaque; never parsed");
        fs::write(
            dir.0.join("asymmetric model.vrmesh.preview.ply"),
            b"other selection",
        )
        .unwrap();
        let Err(ambiguous) = load(&proxy, &cancelled) else {
            panic!("ambiguous files must not load")
        };
        assert!(ambiguous.contains("Two proxy companions"));
    }

    #[test]
    #[ignore = "requires a licensed installed Chaos ply2vrmesh to generate the disposable proxy"]
    fn chaos_proxy_companion_opens_through_the_same_viewer_decoder() {
        use crate::core::{Event, Options, Request, Tool, discover, start};
        use std::time::{Duration, Instant};
        let dir = Scratch::new();
        let proxy = dir.0.join("triangle.vrmesh");
        let src = dir.0.join("triangle.vrmesh.preview.ply");
        let ply = b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n2 0 0\n0 1 0\n3 0 1 2\n";
        fs::write(&src, ply).unwrap();
        let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").expect("tool root"));
        let job = start(Request {
            tool: Tool::Mesh,
            executable: discover(Tool::Mesh, Some(&root)).expect("installed converter"),
            input: src.clone(),
            output: proxy.clone(),
            options: Options::default(),
        })
        .unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            match job
                .events
                .recv_timeout(until.saturating_duration_since(Instant::now()))
            {
                Ok(Event::Done(result)) => {
                    assert_eq!(result.unwrap(), proxy);
                    break;
                }
                Ok(Event::Log(line)) => eprintln!("{line}"),
                Err(error) => {
                    job.cancel.store(true, Ordering::Release);
                    panic!("Proxy fixture did not complete: {error}");
                }
            }
        }
        let original = fs::read(&proxy).unwrap();
        assert!(original.len() > 64);
        let decoded = super::super::decode(&proxy, &AtomicBool::new(false)).unwrap();
        let super::super::Decoded::Mesh(mesh) = decoded else {
            panic!("expected geometry")
        };
        assert!(mesh.proxy_companion);
        assert_eq!((mesh.vertices, mesh.triangles.len()), (3, 1));
        assert_eq!(fs::read(&proxy).unwrap(), original);
        assert_eq!(fs::read(src).unwrap(), ply);
    }

    #[test]
    fn rejects_a_directory_and_honors_cancellation() {
        let dir = Scratch::new();
        let proxy = dir.0.join("scene.vrmesh");
        fs::create_dir(dir.0.join("scene.vrmesh.preview.obj")).unwrap();
        assert!(
            load(&proxy, &AtomicBool::new(false))
                .err()
                .unwrap()
                .contains("regular file")
        );
        assert!(
            load(&proxy, &AtomicBool::new(true))
                .err()
                .unwrap()
                .contains("cancelled")
        );
    }
}
