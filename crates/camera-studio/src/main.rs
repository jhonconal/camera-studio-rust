mod app;
mod cli;
mod file_picker;
mod inspector;
mod preview;
mod state;
mod theme;
mod widgets;

use clap::Parser;

fn main() {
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

/// A small generated window icon: amber rounded square with a dark lens, so
/// the app does not need to ship a platform-specific icon resource.
fn app_icon() -> eframe::egui::IconData {
    const SIZE: usize = 64;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    let centre = (SIZE as f32 - 1.0) / 2.0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let px = x as f32;
            let py = y as f32;
            // Signed distance to a rounded square (corner radius 14).
            let radius = 14.0f32;
            let dx = (px - centre).abs() - (centre - radius);
            let dy = (py - centre).abs() - (centre - radius);
            let outside =
                (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - radius;
            let coverage = (0.5 - outside).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let dist = ((px - centre).powi(2) + (py - centre).powi(2)).sqrt();
            let (r, g, b) = if (dist - 17.0).abs() <= 3.4 || dist <= 7.0 {
                (0x1A, 0x12, 0x05)
            } else {
                (0xF5, 0xA5, 0x24)
            };
            let i = (y * SIZE + x) * 4;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = (coverage * 255.0).round() as u8;
        }
    }
    eframe::egui::IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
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
