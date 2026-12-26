#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod decode;
mod editor;
mod io;
mod render;
mod updater;
mod webview;

use std::path::PathBuf;

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let mut initial_path: Option<PathBuf> = None;
    let mut bench_mode = false;

    for arg in args {
        if arg == "--bench" {
            bench_mode = true;
        } else if initial_path.is_none() {
            initial_path = Some(PathBuf::from(arg));
        }
    }

    if let Err(err) = app::window::run(initial_path, bench_mode) {
        eprintln!("GlassView fatal error: {err}");
        std::process::exit(1);
    }
}
