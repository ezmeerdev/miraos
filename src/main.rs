#![cfg_attr(not(test), windows_subsystem = "windows")]
// The UI module is portable so it can be unit tested on any OS.
#![cfg_attr(not(windows), allow(dead_code))]

mod agents;
mod model;
mod ui;
#[cfg(windows)]
mod win;

/// Run by the agents themselves. Must be quick and must never fail them.
fn hook(agent: &str, state: &str) {
    use std::io::{Read, Write};
    let mut payload = String::new();
    let _ = std::io::stdin().take(4 << 20).read_to_string(&mut payload);
    if let Some(dir) = agents::status_dir() {
        let _ = agents::record(&dir, agent, state, &payload);
    }
    // Antigravity and Codex expect a JSON reply. This one changes nothing.
    let _ = std::io::stdout().write_all(b"{}");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let [_, verb, agent, state] = args.as_slice()
        && verb == "hook"
    {
        return hook(agent, state);
    }
    #[cfg(windows)]
    if let Err(e) = win::run(std::env::args().any(|a| a == "--demo")) {
        win::fatal(&e.to_string());
    }
    #[cfg(not(windows))]
    eprintln!("Mira Island runs on Windows 10 (1809) and newer.");
}
