//! Native Windows GUI entry point (`freefall-ui.exe`).
//! Uses the Windows GUI subsystem in release builds so double-clicking opens
//! the tray icon & floating Command Box with zero console window popup.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("freefall-ui runs on Windows only");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    std::process::exit(freefall_windows::ui::run_ui());
}
