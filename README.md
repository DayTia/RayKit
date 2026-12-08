<p align="center">
  <img src="assets/icons/brand.png" alt="RayKit" width="88">
</p>

<h1 align="center">RayKit</h1>

<p align="center">A native Windows workspace for locally installed V-Ray tools.</p>

This repository contains a source-only snapshot based on RayKit 1.0.0. It does not include installers, portable executables, V-Ray binaries, or the V-Ray SDK.

| Workspace | What it does |
| --- | --- |
| Render & Server | Set up Standalone jobs, track progress, and manage a local render server. |
| Viewer & Profiler | Browse images, EXR layers, and image sequences; inspect timing reports. |
| Utilities | Work with installed V-Ray tools for denoising, conversions, and proxy metadata. |
| Open VFB | Launch the native V-Ray Frame Buffer from a compatible local Standalone installation. |

For mesh previews, open OBJ or PLY directly, or place a companion named <code>&lt;file&gt;.vrmesh.preview.obj</code> or <code>&lt;file&gt;.vrmesh.preview.ply</code> next to the proxy. This source snapshot does not decode VRMesh geometry directly.

## Build on Windows x64

Install Rust with the MSVC toolchain and the Visual Studio C++ Build Tools with a Windows SDK. Then:

~~~powershell
cargo build --locked --release
cargo test --locked
~~~

Operations that call Chaos software require a compatible, separately installed and licensed copy. RayKit is independent and is not affiliated with or endorsed by Chaos. V-Ray is a trademark of Chaos.

## Third-party notices

The bundled [Inter font](assets/fonts/Inter-OFL.txt) and [vendored eframe](vendor/eframe/LICENSE-APACHE) retain their own license terms. No license for the RayKit-specific source is granted by this README.