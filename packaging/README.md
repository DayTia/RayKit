# RayKit for Windows: packaging

RayKit Setup is a Rust/egui Windows application, not an Inno wrapper. The packaging step compresses the installed app with the Windows LZMS buffer codec and verifies a byte-for-byte decompression round trip. Setup is a single offline EXE. Portable is a separate EXE and detects portable mode without an external marker.

Setup runs per-user, writes a RayKit-only install directory, and registers its maintenance executable in Windows Installed apps. Setup detects an existing managed version and offers Update or Repair; newer versions cannot be silently downgraded. Uninstall removes registered program files, maintenance entry and RayKit shortcuts. Removing settings is opt-in. Portable copies, V-Ray and project files are not uninstalled.

Run the build script only on a disposable Windows x64 hosted runner. The smoke test installs and removes RayKit using a scratch folder and current-user Windows registration. No Chaos components are redistributed. See the upstream license notices in the repository.
