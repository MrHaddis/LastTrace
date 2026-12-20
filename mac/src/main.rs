#![cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
mod inventory;
#[cfg(any(target_os = "macos", test))]
mod table;

#[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
compile_error!("LastTrace for macOS requires Apple silicon (ARM64).");

#[cfg(target_os = "macos")]
mod action_style;
#[cfg(target_os = "macos")]
mod button_light;
#[cfg(target_os = "macos")]
mod gui;
#[cfg(target_os = "macos")]
mod platform;

#[cfg(target_os = "macos")]
fn main() -> eframe::Result {
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size([1170.0, 760.0])
        .with_min_inner_size([940.0, 530.0])
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false)
        .with_titlebar_buttons_shown(true);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/LastTrace.png")) {
        viewport = viewport.with_icon(icon);
    }
    let native = eframe::NativeOptions {
        centered: true,
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "LastTrace",
        native,
        Box::new(|cc| Ok(Box::new(gui::LastTrace::new(&cc.egui_ctx)))),
    )
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("This LastTrace target is for macOS. See win/ for Windows.");
}
