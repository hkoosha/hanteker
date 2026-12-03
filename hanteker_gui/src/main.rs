#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod app;
mod device;
mod export;
mod measure;
mod screen;
mod settings;
mod state;

fn main() -> eframe::Result {
    pretty_env_logger::init();

    let state = state::State::load();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Hanteker")
            .with_inner_size(state.window.unwrap_or([1180.0, 720.0]))
            .with_min_inner_size([760.0, 480.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Hanteker",
        options,
        Box::new(|cc| Ok(Box::new(app::HantekerApp::new(cc, state)))),
    )
}
