#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cli;
#[cfg(feature = "demo")]
mod demo;
mod file_picker;
mod inspector;
mod preview;
mod state;
mod theme;
mod widgets;

use clap::Parser;

#[cfg(windows)]
fn attach_parent_console() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    // Best-effort: attaches to an existing parent terminal when invoked from CLI,
    // and silently no-ops when launched from Explorer so no console window pops up.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn main() {
    #[cfg(windows)]
    attach_parent_console();

    let options = cli::Cli::parse();
    match options.command {
        Some(command) => {
            init_tracing(false);
            if let Err(err) = cli::run(command) {
                eprintln!("错误：{err:#}");
                std::process::exit(1);
            }
        }
        None => {
            init_tracing(true);
            if let Err(err) = run_gui() {
                eprintln!("错误：无法启动图形界面：{err:#}");
                std::process::exit(1);
            }
        }
    }
}

fn run_gui() -> anyhow::Result<()> {
    let viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Camera Studio · 摄像头工作站")
        .with_app_id("camera-studio")
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([1120.0, 720.0])
        .with_icon(app_icon());
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Camera Studio",
        options,
        Box::new(|cc| Ok(Box::new(app::CameraStudioApp::new(cc)))),
    )
    .map_err(|err| anyhow::anyhow!("{err}"))
}

/// Window and taskbar icon decoded from the shared PNG asset generated from
/// `assets/logo.png`.
fn app_icon() -> eframe::egui::IconData {
    const ICON_PNG: &[u8] = include_bytes!("../../../assets/icons/icon-256.png");
    let decoded = image::load_from_memory(ICON_PNG)
        .expect("embedded assets/icons/icon-256.png must be a valid PNG")
        .to_rgba8();
    let (width, height) = decoded.dimensions();
    eframe::egui::IconData {
        rgba: decoded.into_raw(),
        width,
        height,
    }
}

fn init_tracing(gui: bool) {
    let default_filter = if gui {
        "warn,camera_studio=info,camera_app=info"
    } else {
        "warn"
    };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_filter));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_icon_decodes_to_256_rgba() {
        let icon = app_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        assert!(icon.rgba.chunks_exact(4).any(|px| px[3] > 0));
    }
}
