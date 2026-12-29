mod cam;
mod comm;
mod config;
mod parser;
mod ui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_transparent(true)
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([900.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "CubePCB",
        options,
        Box::new(|cc| Ok(Box::new(ui::CubePcbApp::new(&cc.egui_ctx)))),
    )
}
