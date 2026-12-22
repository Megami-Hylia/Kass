#![cfg_attr(windows, windows_subsystem = "windows")]
//! Kass.exe: the window (WebView2) and the Kass core in one process.
#[cfg(windows)]
mod branding;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod discord;

fn main() {
    #[cfg(windows)]
    std::process::exit(desktop::run());
}
