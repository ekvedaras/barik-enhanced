// Barik Enhanced 2.x is Rust-only; the Swift app was removed in 2.0.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

mod bar;
mod cli;
mod cmd;
mod config;
mod events;
#[cfg(target_os = "macos")]
mod http;
mod perf;
mod poll;
mod sys;
mod theme;
mod ui;
mod widgets;

#[cfg(target_os = "macos")]
mod platform;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match cli::parse(&args) {
        Ok(None) => {}
        Ok(Some(_command)) => {
            #[cfg(target_os = "macos")]
            platform::push::post(&_command);
            return;
        }
        Err(usage) => {
            eprintln!("{usage}");
            std::process::exit(64);
        }
    }
    #[cfg(target_os = "macos")]
    platform::app::run();
    #[cfg(not(target_os = "macos"))]
    eprintln!("Barik Enhanced runs on macOS only. `cargo test` exercises the portable core.");
}
