<p align="center">
  <img src="assets/icons/brand.png" alt="RayKit logo" width="80">
</p>
<h1 align="center">RayKit</h1>
<p align="center">A native Windows workspace for V-Ray Standalone and its command-line tools.</p>
<p align="center">
  <a href="https://github.com/DayTia/RayKit/releases"><strong>Windows downloads</strong></a> ·
  <a href="#workspace">Workspace</a> ·
  <a href="#build-from-source">Build from source</a>
</p>

<p align="center">
  <img src="assets/readme/workspace.svg" alt="RayKit workspace: render jobs, EXR layers, and timeline in one place" width="920">
</p>

## Windows x64

| Download | Choose it if… |
| :--- | :--- |
| **Setup** | You want a normal per-user installation with repair and uninstall. |
| **Portable** | You want a single EXE without installing RayKit. |

Packages are posted under [Releases](https://github.com/DayTia/RayKit/releases), not stored in the source tree. V-Ray tools and the native VFB require a compatible, separately installed and licensed copy of V-Ray. Neither V-Ray binaries nor the Chaos SDK are included.

## Workspace

| | What you can do |
| :--- | :--- |
| **▶ Render & Server** | Configure V-Ray Standalone jobs, follow progress, and manage a local render server. |
| **▣ Viewer & Profiler** | Inspect images and sequences, switch EXR layers, and read render timing reports. |
| **◇ Utilities** | Denoise images, convert VRIMG to OpenEXR, and work with proxies and maps using local V-Ray tools. |
| **↗ Open VFB** | Open the native V-Ray Frame Buffer from a compatible local Standalone installation. |

**Mesh preview:** Open OBJ or PLY directly. For a `.vrmesh` proxy, place a companion named `<file>.vrmesh.preview.obj` or `<file>.vrmesh.preview.ply` next to it. RayKit does not decode VRMesh geometry directly in this edition.

## Build from source

Install Rust with the MSVC toolchain, Visual Studio C++ Build Tools, and the Windows SDK. In the repository root:

~~~powershell
cargo build --locked --release
cargo test --locked
~~~

## Attribution

RayKit is independent and is not affiliated with or endorsed by Chaos. V-Ray is a trademark of Chaos.

The bundled [Inter font](assets/fonts/Inter-OFL.txt) and [vendored eframe](vendor/eframe/README.md) retain their own license terms. This README does not grant a license for the RayKit-specific source.
