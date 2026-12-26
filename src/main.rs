#![cfg_attr(not(test), windows_subsystem = "windows")]
// The UI module is portable so it can be unit tested on any OS.
#![cfg_attr(not(windows), allow(dead_code))]

mod model;
mod ui;
#[cfg(windows)]
mod win;

fn main() {
    #[cfg(windows)]
    if let Err(e) = win::run(std::env::args().any(|a| a == "--demo")) {
        win::fatal(&e.to_string());
    }
    #[cfg(not(windows))]
    eprintln!("Mira Island runs on Windows 10 (1809) and newer.");
}
