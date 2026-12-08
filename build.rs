use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const BRAND: &str = "assets/icons/brand.ico";
const SETUP: &str = "assets/icons/setup.ico";
const UNINSTALL: &str = "assets/icons/uninstall.ico";

fn windows_role() -> (&'static str, &'static str, &'static str) {
    if env::var_os("CARGO_FEATURE_RAYKIT_UNINSTALL").is_some() {
        (UNINSTALL, "RayKit Uninstall", "RayKit-Uninstall.exe")
    } else if env::var_os("CARGO_FEATURE_RAYKIT_SETUP").is_some() {
        (SETUP, "RayKit Setup", "RayKit-Setup.exe")
    } else {
        (BRAND, "RayKit for V-Ray", "RayKit.exe")
    }
}

fn main() {
    println!("cargo:rerun-if-changed=BUILD_REVISION");
    for icon in [BRAND, SETUP, UNINSTALL] { println!("cargo:rerun-if-changed={icon}"); }
    for key in [
        "RAYKIT_RC",
        "WindowsSdkVerBinPath",
        "WindowsSdkDir",
        "ProgramFiles(x86)",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let target = env::var("TARGET").unwrap();
    if !target.ends_with("-pc-windows-msvc") {
        return;
    }

    let pkg = env::var("CARGO_PKG_VERSION").unwrap();
    let rev = fs::read_to_string("BUILD_REVISION").unwrap();
    let (numeric, product) = version(&pkg, &rev);
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let rc = find_rc().expect("Windows SDK Resource Compiler rc.exe is required; put it on PATH or set RAYKIT_RC to its full path");
    let (icon, description, filename) = windows_role();
    fs::copy(icon, out.join("raykit.ico")).expect("Copy multiresolution RayKit icon");
    fs::write(out.join("raykit.rc"), resource(numeric, &product, description, filename)).expect("Write version resource");
    let status = Command::new(rc)
        .current_dir(&out)
        .args(["/fo", "raykit.res", "raykit.rc"])
        .status()
        .expect("Launch Windows resource compiler");
    assert!(
        status.success(),
        "Windows resource compilation failed: {status}"
    );
    println!(
        "cargo:rustc-link-arg-bin=raykit={}",
        out.join("raykit.res").display()
    );
}

fn find_rc() -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("RAYKIT_RC") {
        let path = PathBuf::from(explicit);
        assert!(
            path.is_absolute() && path.is_file(),
            "RAYKIT_RC must be an absolute path to rc.exe"
        );
        return Some(path);
    }
    if let Some(p) = env::var_os("PATH")
        .into_iter()
        .flat_map(|p| env::split_paths(&p).collect::<Vec<_>>())
        .filter(|p| p.is_absolute())
        .map(|p| p.join("rc.exe"))
        .find(|p| p.is_file())
    {
        return Some(p);
    }
    let host = env::var("HOST").unwrap_or_default();
    let dirs = if host.starts_with("aarch64") {
        ["arm64", "x64", "x86"]
    } else if host.starts_with("i686") {
        ["x86", "x64", "arm64"]
    } else {
        ["x64", "x86", "arm64"]
    };
    let in_version = |base: &Path| {
        dirs.iter()
            .map(|arch| base.join(arch).join("rc.exe"))
            .find(|p| p.is_file())
    };
    if let Some(path) = env::var_os("WindowsSdkVerBinPath").and_then(|p| in_version(Path::new(&p)))
    {
        return Some(path);
    }

    let configured = env::var_os("WindowsSdkDir").map(|p| PathBuf::from(p).join("bin"));
    let conventional = env::var_os("ProgramFiles(x86)")
        .map(|p| PathBuf::from(p).join("Windows Kits").join("10").join("bin"));
    for sdk in [configured, conventional].into_iter().flatten() {
        let mut versions: Vec<_> = fs::read_dir(&sdk)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|e| {
                let path = e.path();
                let version = path
                    .file_name()?
                    .to_str()?
                    .split('.')
                    .map(str::parse::<u16>)
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                Some((version, path))
            })
            .collect();
        versions.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        if let Some(path) = versions.iter().find_map(|(_, p)| in_version(p)) {
            return Some(path);
        }
    }
    None
}

fn version(pkg: &str, revision: &str) -> ([u16; 4], String) {
    let parts = pkg
        .split('.')
        .map(str::parse::<u16>)
        .collect::<Result<Vec<_>, _>>()
        .expect("Version must be numeric major.minor.patch");
    let [a, b, c]: [u16; 3] = parts
        .try_into()
        .expect("Version must be numeric major.minor.patch");
    let revision = revision
        .trim()
        .parse::<u16>()
        .expect("BUILD_REVISION must be numeric");
    let product = if revision == 0 { pkg.to_owned() } else { format!("{pkg}-preview.{revision:02}") };
    ([a, b, c, revision], product)
}

fn resource([a, b, c, d]: [u16; 4], product: &str, description: &str, filename: &str) -> String {
    format!(
        r#"1 ICON "raykit.ico"
1 VERSIONINFO
 FILEVERSION {a},{b},{c},{d}
 PRODUCTVERSION {a},{b},{c},{d}
 FILEFLAGSMASK 0x3fL
 FILEFLAGS 0x2L
 FILEOS 0x40004L
 FILETYPE 0x1L
 FILESUBTYPE 0
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904B0"
  BEGIN
   VALUE "FileDescription", "{description}\0"
   VALUE "FileVersion", "{a}.{b}.{c}.{d}\0"
   VALUE "InternalName", "RayKit\0"
   VALUE "OriginalFilename", "{filename}\0"
   VALUE "ProductName", "RayKit\0"
   VALUE "ProductVersion", "{product}\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x0409, 1200
 END
END
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_and_product_versions_share_manifest_version() {
        let (numeric, product) = version("0.4.9", "01\n");
        assert_eq!(numeric, [0, 4, 9, 1]);
        assert_eq!(product, "0.4.9-preview.01");
        let rc = resource(numeric, &product, "RayKit for V-Ray", "RayKit.exe");
        assert!(rc.contains("FILEVERSION 0,4,9,1") && rc.contains("0.4.9-preview.01"));
    }

    #[test]
    fn icon_has_native_small_sizes_and_matches_the_window_mark() {
        let ico = include_bytes!("assets/icons/brand.ico");
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        let count = u16::from_le_bytes(ico[4..6].try_into().unwrap()) as usize;
        let mut sizes = Vec::new();
        for entry in ico[6..6 + count * 16].chunks_exact(16) {
            let size = if entry[0] == 0 { 256 } else { entry[0] as usize };
            let bytes = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
            let start = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            if size == 256 {
                assert_eq!(&ico[start..start + bytes], include_bytes!("assets/icons/brand.png"));
            }
            sizes.push(size);
        }
        assert_eq!(sizes, [16, 20, 24, 32, 40, 48, 64, 128, 256]);
    }
}
