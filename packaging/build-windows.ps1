$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$target = 'x86_64-pc-windows-msvc'
$manifest = Get-Content -LiteralPath Cargo.toml -Raw
$versionMatch = [regex]::Match($manifest, '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"\s*$')
if (-not $versionMatch.Success) { throw 'RayKit version is missing from Cargo.toml.' }
$version = $versionMatch.Groups[1].Value
$bin = "target/$target/release/raykit.exe"
$tests = @{ }
New-Item -ItemType Directory -Force -Path dist, previews | Out-Null

Write-Host '::group::Install Rust and run locked tests'
rustup toolchain install 1.100.0 --profile minimal
rustup target add --toolchain 1.100.0 $target
cargo +1.100.0 test --locked --target $target
cargo +1.100.0 test --locked --target $target --features standalone-portable portable
Write-Host '::endgroup::'

Write-Host '::group::Build and pack the installed app'
cargo +1.100.0 build --locked --release --target $target
$raw = Join-Path $env:RUNNER_TEMP 'raykit-installed.exe'
Copy-Item -LiteralPath $bin -Destination $raw
$pack = Join-Path $env:RUNNER_TEMP 'raykit-pack.exe'
rustc +1.100.0 --edition 2024 --target $target -O packaging/pack.rs -o $pack
cargo +1.100.0 build --locked --release --target $target --features raykit-uninstall
$uninstaller = Join-Path $env:RUNNER_TEMP 'raykit-uninstaller.exe'
Copy-Item -LiteralPath $bin -Destination $uninstaller
$env:RAYKIT_UNINSTALL_PAYLOAD = Join-Path $env:RUNNER_TEMP 'raykit-uninstaller.lzms'
& $pack $uninstaller $env:RAYKIT_UNINSTALL_PAYLOAD
$env:RAYKIT_SETUP_PAYLOAD = Join-Path $env:RUNNER_TEMP 'raykit-payload.lzms'
& $pack $raw $env:RAYKIT_SETUP_PAYLOAD
if ((Get-Item -LiteralPath $env:RAYKIT_SETUP_PAYLOAD).Length -ge (Get-Item -LiteralPath $raw).Length) {
  throw 'Setup payload was not compressed.'
}
Write-Host '::endgroup::'

Write-Host '::group::Build the portable EXE and custom Rust Setup'
cargo +1.100.0 build --locked --release --target $target --features standalone-portable
$portable="dist/RayKit-$version-Portable-x64.exe"
Copy-Item -LiteralPath $bin -Destination $portable
cargo +1.100.0 test --locked --target $target --features raykit-setup version_tests
cargo +1.100.0 build --locked --release --target $target --features raykit-setup
$setup="dist/RayKit-$version-Setup-x64.exe"
Copy-Item -LiteralPath $bin -Destination $setup
$setup=(Resolve-Path -LiteralPath $setup).Path
foreach ($file in @($setup,$portable,$raw,$uninstaller)) {
  if ((Get-Item -LiteralPath $file).VersionInfo.ProductVersion -ne $version) { throw "Wrong embedded version: $file" }
}
Write-Host '::endgroup::'

Write-Host '::group::Test per-user installation, upgrade, repair, and removal'
$testDir=Join-Path $env:RUNNER_TEMP 'RayKit install smoke'
$app=Join-Path $testDir 'RayKit.exe'
$key='HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\DayTia.RayKit'
function Invoke-Setup($arguments,$expected=0) {
  $process = Start-Process -FilePath $setup -ArgumentList $arguments -PassThru -WindowStyle Hidden
  if (-not $process.WaitForExit(60000)) {
    Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    throw "Setup exceeded the smoke-test deadline: $arguments"
  }
  if ($process.ExitCode -ne $expected) { throw "Setup returned $($process.ExitCode), expected ${expected}: $arguments" }
}
function Check-Payload {
  if ((Get-FileHash $app).Hash -ne (Get-FileHash $raw).Hash) { throw 'Embedded app did not survive install byte for byte.' }
  $entry=Get-ItemProperty -LiteralPath $key
  if ($entry.DisplayName -ne 'RayKit' -or $entry.DisplayVersion -ne $version -or $entry.InstallLocation -ne $testDir) {
    throw 'Wrong Windows install registration.'
  }
  if (-not $entry.UninstallString.EndsWith('" --uninstall')) { throw 'Uninstall command not registered.' }
  $helper = $entry.UninstallString.Substring(1, $entry.UninstallString.LastIndexOf('"')-1)
  $modify = $entry.ModifyPath.Trim('"')
  if ($helper -eq $modify -or -not (Test-Path -LiteralPath $helper) -or -not (Test-Path -LiteralPath $modify)) {
    throw 'Uninstaller and maintenance must be separate files.'
  }
  if ((Get-FileHash $helper).Hash -ne (Get-FileHash $uninstaller).Hash -or
      (Get-Item -LiteralPath $helper).VersionInfo.FileDescription -ne 'RayKit Uninstall' -or
      (Get-Item -LiteralPath $modify).VersionInfo.FileDescription -ne 'RayKit Setup') {
    throw 'Registered helper identity or payload mismatch.'
  }
}
$installArgs="--silent-install `"$testDir`""
Invoke-Setup $installArgs
Check-Payload
$older = if ([version]$version -gt [version]'0.7.4') { '0.7.4' } else { '0.0.0' }
Set-ItemProperty -LiteralPath $key -Name DisplayVersion -Value $older
Invoke-Setup $installArgs
Check-Payload
$newer = "$( ([version]$version).Major + 1 ).0.0"
Set-ItemProperty -LiteralPath $key -Name DisplayVersion -Value $newer
Invoke-Setup $installArgs 1
if ((Get-ItemProperty -LiteralPath $key).DisplayVersion -ne $newer) { throw 'Setup overwrote a newer version.' }
Set-ItemProperty -LiteralPath $key -Name DisplayVersion -Value $version
Remove-Item -LiteralPath $app
Invoke-Setup $installArgs
Check-Payload

# Screenshot job runs the actual built wizard, not a mockup. It doesn't click Install.
. ./packaging/capture-rust-setup.ps1
Save-RustSetupPreview $setup 'maintenance'
Save-RustSetupPreview $setup 'complete' '--capture-setup-done'
$env:RAYKIT_NO_AUTO_UPDATE = '1'
try { Save-RustSetupPreview $app 'vfb-missing-installation' '--capture-vfb-setup-frame' }
catch { Write-Warning ('App frame unavailable on hosted graphics: ' + $_.Exception.Message) }
finally { Remove-Item Env:RAYKIT_NO_AUTO_UPDATE -ErrorAction SilentlyContinue }
$uninstallPreview = (Get-ItemProperty -LiteralPath $key).UninstallString.Split('"')[1]
Save-RustSetupPreview $uninstallPreview 'uninstall'

$data=Join-Path $env:APPDATA 'RayKit'
New-Item -ItemType Directory -Force -Path $data | Out-Null
$settings=Join-Path $data 'smoke-settings.txt'
$sentinel=Join-Path $testDir 'not-owned-by-raykit.txt'
Set-Content -LiteralPath $settings -Value 'keep'
Set-Content -LiteralPath $sentinel -Value 'keep'
Invoke-Setup '--silent-uninstall'
if ((Test-Path -LiteralPath $app) -or (Test-Path -LiteralPath $key) -or -not (Test-Path -LiteralPath $settings) -or -not (Test-Path -LiteralPath $sentinel)) {
  throw 'Uninstall did not preserve unrelated files and optional user settings.'
}
Save-RustSetupPreview $setup 'fresh'
$purgeDir=Join-Path $env:RUNNER_TEMP 'RayKit clean purge smoke'
Invoke-Setup "--silent-install `"$purgeDir`""
$registered=(Get-ItemProperty -LiteralPath $key).UninstallString
$registeredExe=$registered.Substring(1, $registered.LastIndexOf('"')-1)
$uninstaller=Start-Process -FilePath $registeredExe -ArgumentList '--silent-uninstall-purge' -PassThru -WindowStyle Hidden
if (-not $uninstaller.WaitForExit(60000) -or $uninstaller.ExitCode -ne 0) { throw 'Registered maintenance executable could not uninstall.' }
for ($i=0; $i -lt 40 -and (Test-Path -LiteralPath $registeredExe); $i++) { Start-Sleep -Milliseconds 250 }
if ((Test-Path -LiteralPath $settings) -or (Test-Path -LiteralPath $key) -or (Test-Path -LiteralPath $registeredExe)) { throw 'Opt-in settings or maintenance cleanup failed.' }
Write-Host '::endgroup::'
Get-ChildItem dist -Filter '*.exe' | Sort-Object Name | ForEach-Object {
  '{0}  {1}' -f (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant(), $_.Name
} | Set-Content -Encoding ascii -Path dist/SHA256SUMS.txt
