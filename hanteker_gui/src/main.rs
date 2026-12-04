#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod app;
mod device;
mod export;
mod measure;
mod retain;
mod screen;
mod settings;
mod state;

fn main() -> eframe::Result {
    pretty_env_logger::init();

    let state = state::State::load();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("the icon is a PNG");
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Hanteker")
            // A window on Wayland has no icon of its own: it gets that of
            // the desktop entry named as its application, hanteker.desktop.
            .with_app_id("hanteker")
            .with_icon(icon)
            // High enough for the controls of a device without a generator,
            // which are the most, to need no scrolling.
            .with_inner_size(state.window.unwrap_or([1280.0, 740.0]))
            // Or the window gets no more than three quarters of the screen,
            // which is less than that on the screen of a laptop.
            .with_clamp_size_to_monitor_size(false)
            // Narrower, and the row of measurements under the screen, which
            // is 850 points next to the 300 of the controls, loses its end.
            .with_min_inner_size([1200.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Hanteker",
        options,
        Box::new(|cc| Ok(Box::new(app::HantekerApp::new(cc, state)))),
    )
}
