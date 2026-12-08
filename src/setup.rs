//! Per-user Windows installer. All paths are checked; scenes and vendor tools are never targets.
use std::{env, ffi::OsStr, fs, io::Write, os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Component, Path, PathBuf}, process::Command};
pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");
const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\DayTia.RayKit";
const MARKER: &str = ".raykit-installed";
const PRODUCT: &str = "DayTia.RayKit\n";
const APP: &str = "RayKit.exe";
const LEGAL: &str = "RayKit-Third-Party-Notices.txt";
const MAINT: &str = "RayKit-Maintenance.exe";
const UNINSTALL: &str = "RayKit-Uninstall.exe";
const NO_WINDOW: u32 = 0x08000000;
const REPARSE: u32 = 0x400;
#[cfg(not(feature = "raykit-uninstall"))]
static PAYLOAD: &[u8] = include_bytes!(env!("RAYKIT_SETUP_PAYLOAD"));
#[cfg(not(feature = "raykit-uninstall"))]
static UNINSTALL_PAYLOAD: &[u8] = include_bytes!(env!("RAYKIT_UNINSTALL_PAYLOAD"));

#[link(name = "user32")]
unsafe extern "system" {
    fn SystemParametersInfoW(action: u32, param: u32, value: *mut i32, flags: u32) -> i32;
}
pub fn reduced_motion() -> bool {
    let mut enabled = 1;
    let ok = unsafe { SystemParametersInfoW(0x1042, 0, &mut enabled, 0) };
    ok != 0 && enabled == 0
}
fn err(e: impl std::fmt::Display) -> String { e.to_string() }
fn sys(name: &str) -> Command {
    let root = env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let mut c = Command::new(root.join("System32").join(name));
    c.creation_flags(NO_WINDOW);
    c
}
fn local() -> Result<PathBuf, String> { env::var_os("LOCALAPPDATA").map(PathBuf::from).ok_or("LOCALAPPDATA is unavailable.".into()) }
pub fn default_install_dir() -> Result<PathBuf, String> { Ok(local()?.join("Programs").join("RayKit")) }
fn maint() -> Result<PathBuf, String> { Ok(local()?.join("DayTia").join("RayKit Maintenance").join(MAINT)) }
fn query(value: &str) -> Option<String> {
    // Use PowerShell to emit UTF-8 for paths containing characters outside the console code page.
    let out = ps(r"$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[System.Text.Encoding]::UTF8; $k='HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\DayTia.RayKit'; if(Test-Path -LiteralPath $k){[Console]::Write((Get-ItemPropertyValue -LiteralPath $k -Name $env:RK_PROPERTY -ErrorAction SilentlyContinue))}", &[("RK_PROPERTY",OsStr::new(value))]).ok()?;
    let s = String::from_utf8(out).ok()?;
    (!s.is_empty()).then_some(s)
}
pub fn installed() -> Option<(PathBuf, String)> {
    let path = PathBuf::from(query("InstallLocation")?);
    let version = query("DisplayVersion")?;
    safe_path(&path).ok()?;
    owned(&path).then_some((path,version))
}
fn ps(script: &str, vars: &[(&str,&OsStr)]) -> Result<Vec<u8>,String> {
    let mut c=sys(r"WindowsPowerShell\v1.0\powershell.exe");
    c.args(["-NoProfile","-NonInteractive","-Command",script]);
    for (k,v) in vars { c.env(k,v); }
    let out=c.output().map_err(err)?;
    if out.status.success() { Ok(out.stdout) } else {
        let msg=String::from_utf8_lossy(&out.stderr);
        Err(if msg.trim().is_empty() {"Windows could not complete this action.".into()} else {msg.trim().to_string()})
    }
}
fn safe_path(p: &Path) -> Result<(),String> {
    use std::path::Prefix;
    let mut it = p.components();
    if !matches!(it.next(), Some(Component::Prefix(x)) if matches!(x.kind(), Prefix::Disk(_)))
        || !matches!(it.next(), Some(Component::RootDir)) {
        return Err("Choose a full path on a local drive.".into());
    }
    let mut count=0;
    for part in it {
        let Component::Normal(part)=part else { return Err("Choose a folder without parent or device paths.".into()); };
        count+=1;
        let s=part.to_string_lossy();
        if s.ends_with(['.',' ']) || s.contains([':', '"', '\r', '\n', '<','>','|','*','?']) {
            return Err("The folder name contains unsupported characters.".into());
        }
    }
    if count < 2 { return Err("Choose a dedicated RayKit folder, not a drive root or system directory.".into()); }
    for part in p.ancestors().filter(|v| v.has_root()) {
        match fs::symlink_metadata(part) {
            Ok(m) if m.file_attributes() & REPARSE != 0 => return Err("Choose a folder without junctions or symbolic links.".into()),
            Ok(m) if !m.is_dir() => return Err("A file is blocking the selected folder.".into()),
            Ok(_) => {},
            Err(e) if e.kind()==std::io::ErrorKind::NotFound => {},
            Err(e) => return Err(err(e)),
        }
    }
    Ok(())
}
fn regular(p:&Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && (m.file_attributes() & REPARSE)==0)
}
fn owned(p:&Path) -> bool {
    let path=p.join(MARKER);
    regular(&path) && fs::metadata(&path).is_ok_and(|m| m.len()<=64) &&
        fs::read_to_string(path).is_ok_and(|s| s==PRODUCT)
}
fn parse_version(v:&str)->Option<[u32;3]> {
    if !v.bytes().all(|b| b.is_ascii_digit() || b == b'.') { return None; }
    let mut s=v.split('.');
    let a=[s.next()?.parse().ok()?,s.next()?.parse().ok()?,s.next()?.parse().ok()?];
    s.next().is_none().then_some(a)
}
pub(super) fn version_cmp(installed: &str) -> Option<std::cmp::Ordering> {
    Some(parse_version(installed)?.cmp(&parse_version(VERSION)?))
}

#[cfg(test)]
mod version_tests {
    use super::*;
    use std::cmp::Ordering::{Equal, Greater, Less};

    #[test]
    fn same_version_source_selects_repair_and_older_selects_upgrade() {
        assert_eq!(version_cmp(VERSION), Some(Equal));
        assert_eq!(version_cmp("0.7.1"), Some(Less));
        assert_eq!(version_cmp("999.0.0"), Some(Greater));
        for bad in ["", "0.7", "v0.7.2", "0.7.2-preview", "0.7.2.1", "0.7.+2"] {
            assert_eq!(version_cmp(bad), None);
        }
    }
}

#[link(name="kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attr:*const std::ffi::c_void, owner:i32, name:*const u16)->*mut std::ffi::c_void;
    fn GetLastError()->u32;
    fn ReleaseMutex(h:*mut std::ffi::c_void)->i32;
    fn CloseHandle(h:*mut std::ffi::c_void)->i32;
}
struct Lock(*mut std::ffi::c_void);
impl Lock {
    fn acquire()->Result<Self,String> {
        let n:Vec<_>="Local\\DayTia.RayKit.Setup.Operation\0".encode_utf16().collect();
        let h=unsafe {CreateMutexW(std::ptr::null(),1,n.as_ptr())};
        if h.is_null(){return Err(err(std::io::Error::last_os_error()));}
        if unsafe {GetLastError()}==183{
            unsafe {CloseHandle(h);}
            return Err("Another RayKit setup operation is already running.".into());
        }
        Ok(Self(h))
    }
}
impl Drop for Lock { fn drop(&mut self){unsafe {ReleaseMutex(self.0);CloseHandle(self.0);} } }

struct Replace { dest:PathBuf, backup:Option<PathBuf> }
impl Replace {
    fn begin(dest:&Path, data:&[u8])->Result<Self,String> {
        let name=dest.file_name().ok_or("No destination filename")?.to_string_lossy();
        let stage=dest.with_file_name(format!(".{name}.{}.staged", std::process::id()));
        let old=dest.with_file_name(format!(".{name}.{}.old", std::process::id()));
        let mut out=fs::OpenOptions::new().write(true).create_new(true).open(&stage).map_err(err)?;
        let wrote=out.write_all(data).and_then(|_|out.sync_all());
        drop(out);
        if let Err(e)=wrote { let _=fs::remove_file(&stage);return Err(err(e)); }
        let backup=if dest.exists() {
            if !regular(dest) || old.exists() { let _=fs::remove_file(&stage);return Err(format!("Cannot replace {}",dest.display())); }
            if let Err(e)=fs::rename(dest,&old) { let _=fs::remove_file(&stage);return Err(format!("Close RayKit before continuing, or choose a writable folder. {e}")); }
            Some(old)
        } else { None };
        if let Err(e)=fs::rename(&stage,dest) {
            if let Some(p)=&backup{let _=fs::rename(p,dest);}
            let _=fs::remove_file(&stage);
            return Err(err(e));
        }
        Ok(Self{dest:dest.to_owned(),backup})
    }
    fn commit(&self){ if let Some(p)=&self.backup {let _=fs::remove_file(p);} }
    fn rollback(&self){let _=fs::remove_file(&self.dest);if let Some(p)=&self.backup{let _=fs::rename(p,&self.dest);} }
}
fn registry(path:&Path, helper:&Path, uninstaller:&Path, exe:&Path) -> Result<(),String> {
    ps(r#"$ErrorActionPreference='Stop'
    $k='HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\DayTia.RayKit'
    $null=New-Item -Path $k -Force
    $data=@{DisplayName='RayKit';DisplayVersion=$env:RK_VERSION;Publisher='DayTia';
      InstallLocation=$env:RK_DIR;DisplayIcon=$env:RK_APP;
      UninstallString=([char]34+$env:RK_UNINSTALL+[char]34+' --uninstall');
      ModifyPath=([char]34+$env:RK_MAINT+[char]34)}
    foreach($n in $data.Keys){$null=New-ItemProperty -LiteralPath $k -Name $n -Value $data[$n] -PropertyType String -Force}
    $null=New-ItemProperty -LiteralPath $k -Name NoModify -Value 0 -PropertyType DWord -Force"#,
        &[("RK_VERSION",OsStr::new(VERSION)),("RK_DIR",path.as_os_str()),("RK_APP",exe.as_os_str()),("RK_MAINT",helper.as_os_str()),("RK_UNINSTALL",uninstaller.as_os_str())])?;
    Ok(())
}
fn shortcuts(exe:&Path, desktop:bool, delete:bool)->Result<(),String>{
    ps(r#"$ErrorActionPreference='Stop'
    $shell=New-Object -ComObject WScript.Shell
    $start=[Environment]::GetFolderPath('Programs')
    $desk=[Environment]::GetFolderPath('DesktopDirectory')
    foreach($folder in @($start,$desk)){
      if([string]::IsNullOrEmpty($folder)){continue}
      $link=Join-Path $folder 'RayKit.lnk'
      if(Test-Path -LiteralPath $link){
        $s=$shell.CreateShortcut($link)
        if($s.TargetPath -ne $env:RK_APP){continue}
        if($env:RK_REMOVE -eq 'yes'){Remove-Item -LiteralPath $link}
        continue
      }
      if($env:RK_REMOVE -eq 'yes' -or ($folder -eq $desk -and $env:RK_DESKTOP -ne 'yes')){continue}
      $s=$shell.CreateShortcut($link); $s.TargetPath=$env:RK_APP
      $s.WorkingDirectory=[IO.Path]::GetDirectoryName($env:RK_APP)
      $s.IconLocation=$env:RK_APP+',0';$s.Save()
    }"#,&[("RK_APP",exe.as_os_str()),("RK_DESKTOP",OsStr::new(if desktop{"yes"}else{"no"})),("RK_REMOVE",OsStr::new(if delete{"yes"}else{"no"}))])?;
    Ok(())
}
#[cfg(feature = "raykit-uninstall")]
pub fn install(_: &Path, _: bool, _: impl FnMut(f32, &'static str)) -> Result<PathBuf, String> {
    Err("Use RayKit Setup to install or repair RayKit.".into())
}
#[cfg(not(feature = "raykit-uninstall"))]
pub fn install(path:&Path, desktop:bool, mut progress:impl FnMut(f32,&'static str))->Result<PathBuf,String>{
    let _lock=Lock::acquire()?;
    progress(0.08,"Checking the destination");
    safe_path(path)?;
    let previous=installed();
    if let Some((old, ver))=&previous {
        if !old.as_os_str().to_string_lossy().eq_ignore_ascii_case(&path.as_os_str().to_string_lossy()) {
            return Err("An existing RayKit install must be updated in its current folder.".into());
        }
        if version_cmp(ver).is_none_or(|installed| installed.is_gt()) {
            return Err("A newer or unrecognized version is already installed.".into());
        }
    }
    if path.exists() && !owned(path) && fs::read_dir(path).map_err(err)?.next().is_some(){
        return Err("Choose a new or empty folder. Setup will not overwrite a portable copy or other files.".into());
    }
    if path.join("RayKit.portable").exists() || path.join("RayKit-data").exists(){
        return Err("This is a portable RayKit folder. Select a separate folder.".into());
    }
    let helper=maint()?;
    let helper_dir=helper.parent().ok_or("No maintenance directory")?;
    safe_path(helper_dir)?;
    progress(0.22,"Unpacking the application");
    let app=crate::setup_codec::unpack(PAYLOAD).map_err(err)?;
    let uninstaller=crate::setup_codec::unpack(UNINSTALL_PAYLOAD).map_err(err)?;
    if uninstaller.get(..2)!=Some(b"MZ"){return Err("The embedded uninstaller is not a Windows executable.".into());}
    let uninstall_path=helper_dir.join(UNINSTALL);
    if app.get(..2)!=Some(b"MZ"){return Err("The embedded application is not a Windows executable.".into());}
    fs::create_dir_all(path).map_err(err)?;
    fs::create_dir_all(helper_dir).map_err(err)?;
    let exe=path.join(APP);
    let mut staged=Vec::new();
    let legal = concat!(
        "Inter font\n\n", include_str!("../packaging/Inter-OFL.txt"),
        "\n\nVendored eframe\n\n", include_str!("../vendor/eframe/LICENSE-APACHE"),
    );
    let result=(|| {
        progress(0.55,"Writing RayKit files");
        staged.push(Replace::begin(&exe,&app)?);
        staged.push(Replace::begin(&path.join(MARKER),PRODUCT.as_bytes())?);
        staged.push(Replace::begin(&path.join(LEGAL),legal.as_bytes())?);
        let current=env::current_exe().map_err(err)?;
        if current!=helper {
            staged.push(Replace::begin(&helper,&fs::read(current).map_err(err)?)?);
        }
        progress(0.79,"Registering in Windows");
        staged.push(Replace::begin(&uninstall_path,&uninstaller)?);
        registry(path,&helper,&uninstall_path,&exe)?;
        progress(0.90,"Adding shortcuts");
        if let Err(e)=shortcuts(&exe,desktop,false){eprintln!("RayKit shortcut could not be created: {e}");}
        Ok::<_,String>(())
    })();
    match result {
        Ok(())=>{for s in &staged{s.commit();}},
        Err(e)=>{for s in staged.iter().rev(){s.rollback();} return Err(e);}
    }
    progress(1.,"Ready");
    Ok(exe)
}
fn remove_file(p:&Path)->Result<(),String>{
    match fs::symlink_metadata(p){
        Ok(m) if m.is_file() && m.file_attributes() & REPARSE==0 => fs::remove_file(p).map_err(err),
        Ok(_)=>Err("Refusing to remove a file redirected to another location.".into()),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(()),
        Err(e)=>Err(err(e)),
    }
}
pub fn uninstall(purge_settings:bool, mut progress:impl FnMut(f32,&'static str))->Result<(),String>{
    let _lock=Lock::acquire()?;
    let (dir,_)=installed().ok_or("No managed RayKit installation was found.")?;
    let exe=dir.join(APP);
    progress(0.18,"Removing RayKit");
    remove_file(&exe).map_err(|e|format!("Close RayKit before uninstalling: {e}"))?;
    progress(0.50,"Removing shortcuts");
    shortcuts(&exe,false,true)?;
    if purge_settings {
        if let Some(appdata)=env::var_os("APPDATA"){
            let data=PathBuf::from(appdata).join("RayKit");
            if data.exists(){safe_path(&data)?; fs::remove_dir_all(data).map_err(err)?;}
        }
    }
    progress(0.85,"Removing the Windows application entry");
    let status=sys("reg.exe").args(["delete",KEY,"/f"]).status().map_err(err)?;
    if !status.success(){return Err("Windows could not remove the RayKit application entry.".into());}
    remove_file(&dir.join(LEGAL))?;
    remove_file(&dir.join(MARKER))?;
    let _=fs::remove_dir(&dir); // User-provided contents are never recursively removed.
    let helper=maint()?;
    let helper_dir=helper.parent().ok_or("No maintenance directory")?;
    safe_path(helper_dir)?;
    let uninstall_path=helper_dir.join(UNINSTALL);
    let me=env::current_exe().map_err(err)?;
    let same = |path: &Path| path.as_os_str().to_string_lossy().eq_ignore_ascii_case(&me.as_os_str().to_string_lossy());
    let mut deferred = None;
    for executable in [&helper, &uninstall_path] {
        if same(executable) { deferred = Some(executable); }
        else { remove_file(executable)?; }
    }
    if let Some(executable)=deferred {
        // Remove only the current trusted maintenance executable after exit.
        let mut c=sys(r"WindowsPowerShell\v1.0\powershell.exe");
        c.args(["-NoProfile","-NonInteractive","-Command",r"$ErrorActionPreference='SilentlyContinue'; Wait-Process -Id ([int]$env:RK_PID) -Timeout 86400; if(-not (Get-Process -Id ([int]$env:RK_PID) -ErrorAction SilentlyContinue)){ Remove-Item -LiteralPath $env:RK_SELF -ErrorAction SilentlyContinue; $d=[IO.Path]::GetDirectoryName($env:RK_SELF); if(@(Get-ChildItem -LiteralPath $d -Force).Count -eq 0){Remove-Item -LiteralPath $d -ErrorAction SilentlyContinue} }"]);
        c.env("RK_PID",std::process::id().to_string()).env("RK_SELF",executable);
        c.spawn().map_err(err)?;
    } else {
        let _=fs::remove_dir(helper_dir);
    }
    progress(1.,"Removed");
    Ok(())
}
/// Non-interactive mode is explicit and used only by cloud package tests.
pub fn quiet_args()->Option<Result<(),String>> {
    let args:Vec<_>=env::args_os().skip(1).collect();
    match args.as_slice(){
        [flag, path] if flag=="--silent-install"=>Some(install(Path::new(path),false,|_,_|{}).map(|_|())),
        [flag] if flag=="--silent-uninstall"=>Some(uninstall(false,|_,_|{})),
        [flag] if flag=="--silent-uninstall-purge"=>Some(uninstall(true,|_,_|{})),
        _=>None,
    }
}
