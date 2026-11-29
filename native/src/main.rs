//! Limusic with a native Rust interface: egui for the window, the existing `innertube` crate for
//! YouTube Music and the existing `player` crate (libmpv) for audio. No webview.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod controller;
mod engine;
mod proxy;
mod queue;
mod ui;

use eframe::egui;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .init();

    // Network work only, so two workers are plenty.
    let runtime =
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let _guard = runtime.enter();
    proxy::start();

    let handle = runtime.handle().clone();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Limusic Native")
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([640.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native(
        "limusic-native",
        options,
        Box::new(move |cc| {
            let app = ui::App::new(handle, cc.egui_ctx.clone())?;
            Ok(Box::new(app))
        }),
    )?;
    Ok(())
}
