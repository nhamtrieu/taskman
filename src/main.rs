mod app;
mod apps;
#[cfg(feature = "dev")]
mod dev;
mod icon;
mod settings;
mod sys;
mod tray;
mod ui;

fn main() -> eframe::Result {
    if std::env::args().any(|a| a == "--tray") {
        tray::run();
        return Ok(());
    }
    app::listen_for_raise();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Task Manager")
            .with_app_id("taskman")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([760.0, 480.0])
            .with_icon(icon::icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Task Manager",
        options,
        Box::new(|cc| Ok(Box::new(app::TaskApp::new(cc)))),
    )
}
