# Check a trusted portable package on an unswitched private desktop.
# Requires an interactive Windows session; no screen capture, input, install, or Git.
[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$PackageDirectory,
    [Parameter(Mandatory=$true)][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$ExpectedSha256,
    [string]$ExistingVrayRoot
)
$ErrorActionPreference='Stop'
$root=Join-Path $env:TEMP ('RayKit Portable Smoke '+[Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
public static class RayKitPortableSmoke {
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
  struct Startup {
    public uint cb; public string reserved, desktop, title;
    public uint x,y,w,h,charsX,charsY,fill,flags;
    public ushort show, reservedCount; public IntPtr reserved2, stIn, stOut, stErr;
  }
  [StructLayout(LayoutKind.Sequential)] struct Proc { public IntPtr process, thread; public uint pid, tid; }
  delegate bool Each(IntPtr window, IntPtr arg);
  [DllImport("user32.dll", EntryPoint="CreateDesktopW", CharSet=CharSet.Unicode, SetLastError=true)]
  static extern IntPtr CreateDesktop(string name, IntPtr device, IntPtr mode, uint flags, uint access, IntPtr attributes);
  [DllImport("user32.dll", SetLastError=true)] static extern bool CloseDesktop(IntPtr desktop);
  [DllImport("user32.dll", SetLastError=true)] static extern bool EnumDesktopWindows(IntPtr desktop, Each each, IntPtr arg);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window,out uint pid);
  [DllImport("user32.dll", EntryPoint="GetWindowTextW", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int cap);
  [DllImport("user32.dll", EntryPoint="SendMessageTimeoutW", SetLastError=true)] static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, IntPtr l, uint flags, uint ms, out IntPtr result);
  [DllImport("user32.dll", EntryPoint="PostMessageW", SetLastError=true)] static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
  [DllImport("kernel32.dll", EntryPoint="CreateProcessW", CharSet=CharSet.Unicode, SetLastError=true)]
  static extern bool CreateProcess(string executable, IntPtr command, IntPtr processAttr, IntPtr threadAttr, bool inherit, uint flags, IntPtr environment, string path, ref Startup startup, out Proc proc);
  [DllImport("kernel32.dll", SetLastError=true)] static extern bool CloseHandle(IntPtr handle);
  [DllImport("kernel32.dll", SetLastError=true)] static extern bool TerminateProcess(IntPtr handle, uint exit);
  [DllImport("kernel32.dll", SetLastError=true)] static extern uint WaitForSingleObject(IntPtr handle,uint ms);
  [DllImport("kernel32.dll", SetLastError=true)] static extern bool GetExitCodeProcess(IntPtr handle,out uint exit);
  public static int Run(string exe) {
    var name="RayKitSmoke_"+Guid.NewGuid().ToString("N");
    var desk=CreateDesktop(name,IntPtr.Zero,IntPtr.Zero,0,0x01ff,IntPtr.Zero);
    if(desk==IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(),"CreateDesktop");
    var s=new Startup(); var p=new Proc(); s.cb=(uint)Marshal.SizeOf(typeof(Startup)); s.desktop=name;
    try {
      if(!CreateProcess(exe,IntPtr.Zero,IntPtr.Zero,IntPtr.Zero,false,0,IntPtr.Zero,Path.GetDirectoryName(exe),ref s,out p))
        throw new Win32Exception(Marshal.GetLastWin32Error(),"CreateProcess on private desktop");
      var watch=Stopwatch.StartNew(); IntPtr root=IntPtr.Zero;
      while(watch.ElapsedMilliseconds<15000 && root==IntPtr.Zero) {
        if(WaitForSingleObject(p.process,100)==0) {
          uint exit; GetExitCodeProcess(p.process,out exit); throw new InvalidOperationException("Exited before native window: "+exit);
        }
        EnumDesktopWindows(desk,delegate(IntPtr w,IntPtr ignored) {
          uint pid;GetWindowThreadProcessId(w,out pid);
          if(pid!=p.pid)return true;
          var title=new StringBuilder(64);GetWindowText(w,title,64);
          if(title.ToString()!="RayKit")return true;
          root=w; return false;
        },IntPtr.Zero);
      }
      if(root==IntPtr.Zero)throw new TimeoutException("No owned RayKit native window");
      int ready=(int)watch.ElapsedMilliseconds;
      Thread.Sleep(1600);
      IntPtr ignoredResult;
      if(SendMessageTimeout(root,0,IntPtr.Zero,IntPtr.Zero,2,1000,out ignoredResult)==IntPtr.Zero)
        throw new InvalidOperationException("RayKit window was not responsive");
      if(!PostMessage(root,0x0010,IntPtr.Zero,IntPtr.Zero))throw new Win32Exception(Marshal.GetLastWin32Error(),"Request normal close");
      if(WaitForSingleObject(p.process,5000)!=0)throw new TimeoutException("Owned RayKit process did not close normally");
      uint result;
      if(!GetExitCodeProcess(p.process,out result) || result!=0)throw new InvalidOperationException("Exit was not zero: "+result);
      return ready;
    } finally {
      if(p.process!=IntPtr.Zero) {
        if(WaitForSingleObject(p.process,0)==258){TerminateProcess(p.process,1); WaitForSingleObject(p.process,3000);}
        CloseHandle(p.process);
      }
      if(p.thread!=IntPtr.Zero)CloseHandle(p.thread);
      CloseDesktop(desk);
    }
  }
}
'@
$source=(Resolve-Path -LiteralPath $PackageDirectory).ProviderPath
$hash=$ExpectedSha256
function New-Case($name) {
 $dest=Join-Path $root $name; New-Item -ItemType Directory -Path $dest | Out-Null
 foreach($f in @('RayKit.exe','RayKit.portable')){Copy-Item -LiteralPath (Join-Path $source $f) -Destination $dest}
 if((Get-FileHash -LiteralPath (Join-Path $dest 'RayKit.exe')).Hash -ne $hash){throw 'Binary hash mismatch'}
 $dest
}
$appdata=Join-Path $root 'Synthetic APPDATA'; New-Item -ItemType Directory -Path $appdata | Out-Null
$originalAppData=$env:APPDATA
try {
 $env:APPDATA=$appdata
 $missing=Join-Path $root 'V-Ray intentionally absent'
 if(Test-Path -LiteralPath $missing){throw 'Missing-installation path is unexpectedly occupied'}
 $cases=@(@('Fresh auto',''), @('Missing selected V-Ray',$missing))
 if($ExistingVrayRoot) {
  $existing=(Resolve-Path -LiteralPath $ExistingVrayRoot).ProviderPath
  if(-not (Test-Path -LiteralPath (Join-Path $existing 'res\libs\win64\vray.exe') -PathType Leaf)){
   throw 'ExistingVrayRoot must identify a Cinema 4D V-Ray bundle with Standalone'
  }
  $cases+=,@('Existing V-Ray',$existing)
 }
 foreach($case in $cases){
 $dest=New-Case $case[0]; $data=Join-Path $dest 'RayKit-data'; $cfg=Join-Path $data 'tool-directory.txt'
 if($case[1]){New-Item -ItemType Directory -Path $data | Out-Null; [IO.File]::WriteAllText($cfg,$case[1],[Text.UTF8Encoding]::new($false))}
 foreach($launch in @(1,2)){
  $ms=[RayKitPortableSmoke]::Run((Join-Path $dest 'RayKit.exe'))
  if($case[1] -and (Get-Content -LiteralPath $cfg -Raw) -ne $case[1]){throw 'Settings unexpectedly changed'}
  if(-not $case[1] -and (Test-Path -LiteralPath $data)){throw 'Read-only startup created executable-relative settings'}
  "$($case[0]): launch $launch, native window ${ms}ms, responsive, normal exit 0"
 }
}
if(Test-Path -LiteralPath (Join-Path $appdata 'RayKit')){throw 'Portable run wrote app settings to APPDATA'}
"PASS: isolated settings; preview binary unchanged; run directory $root"
} finally {
 [Environment]::SetEnvironmentVariable('APPDATA',$originalAppData,'Process')
}
