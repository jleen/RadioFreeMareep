// No console window on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod browser;
mod config;
mod m3u;

fn main() -> eframe::Result {
    let cfg = config::Config::load();
    let size = cfg.window_size.unwrap_or([1100.0, 700.0]);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("RadioFreeMareep")
            .with_inner_size(size)
            .with_min_inner_size([500.0, 300.0]),
        ..Default::default()
    };
    eframe::run_native(
        "RadioFreeMareep",
        options,
        Box::new(|_cc| Ok(Box::new(app::App::new(cfg)))),
    )
}
