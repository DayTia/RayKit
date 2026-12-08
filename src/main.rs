#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod art;
#[cfg(any(test, all(windows, not(feature = "raykit-setup"))))]
mod app_update;
mod core;
use core::proxy_info;
mod dialogs;
mod deep_exr;
mod exr_windows;
#[cfg(any(windows, test))]
mod gpu_metrics;
mod installations;
mod installation_check;
mod presets;
mod profile_report;
mod recent_scenes;
mod render_progress;
mod render_timing;
mod server;
mod tiled_export;
mod ui;
mod viewer;
#[cfg(windows)]
mod native_vfb;
#[cfg(windows)]
mod window_material;
mod vrimg_export;

#[cfg(all(windows, feature = "raykit-setup"))]
mod setup;
#[cfg(all(windows, feature = "raykit-setup"))]
use setup::{default_install_dir, install, installed, reduced_motion, uninstall};
#[cfg(all(windows, feature = "raykit-setup"))]
mod setup_codec;
#[cfg(all(windows, feature = "raykit-setup"))]
mod setup_ui;

#[cfg(all(windows, feature = "raykit-setup"))]
fn main() -> eframe::Result<()> {
    if let Some(result) = setup::quiet_args() {
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let result = if cfg!(feature = "raykit-uninstall") || std::env::args_os().any(|arg| arg == "--uninstall") {
        setup_ui::run_uninstall()
    } else {
        setup_ui::run()
    };
    if let Err(error) = &result { eprintln!("RayKit Setup startup: {error}"); }
    result
}

#[cfg(not(all(windows, feature = "raykit-setup")))]
fn main() -> eframe::Result<()> {
    ui::run()
}

#[cfg(test)]
mod chaos_acceptance;
#[cfg(test)]
mod proxy_geometry_contract;
