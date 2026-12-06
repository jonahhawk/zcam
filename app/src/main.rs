#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod data;
mod data_tables;
mod dexel;
mod geom;
mod glview;
mod icons;
mod model;
mod ops2d;
mod ops3d;
mod post;
mod sim;
mod toolpath;
mod view;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let shot = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from);

    if let Some(out) = args.iter().position(|a| a == "--gcode").and_then(|i| args.get(i + 1)) {
        let post = match args.iter().position(|a| a == "--post").and_then(|i| args.get(i + 1)).map(|s| s.to_lowercase()) {
            Some(p) if p == "grbl" => Some(model::PostKind::Grbl),
            Some(p) if p == "fanuc" => Some(model::PostKind::Fanuc),
            Some(p) if p == "haas" => Some(model::PostKind::Haas),
            Some(p) if p == "mach3" => Some(model::PostKind::Mach3),
            _ => None,
        };
        let mut app = app::CamApp::new(None);
        let text = app.gcode_text(post);
        std::fs::write(out, text).expect("could not write the G-code file");
        return Ok(());
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(concat!("ZCAM ", env!("ZCAM_VERSION"), " — 2½ & 3 axis milling"))
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([900.0, 600.0]);
    if shot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    // A depth buffer for the solid stock view, smoothed edges for everything.
    let mut options = eframe::NativeOptions { viewport, depth_buffer: 24, multisampling: 4, ..Default::default() };
    #[cfg(target_os = "macos")]
    if shot.is_some() {
        options.event_loop_builder = Some(Box::new(|b| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            b.with_activate_ignoring_other_apps(false);
        }));
    }
    options.run_and_return = false;
    eframe::run_native(
        "ZCAM",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::light());
            Ok(Box::new(app::CamApp::new(shot)))
        }),
    )
}
