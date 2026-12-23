#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod bidi;
mod cut;
mod demo;
mod engine;
mod gpu;
mod media;
mod memory;
mod mux;
mod ops;
mod player;
mod profiles;
#[cfg(test)]
mod real_media;
mod selftest;
mod settings;
mod text;
use selftest::selftest;

use eframe::egui;
use std::path::PathBuf;

const HELP: &str = "ReelForge - video and audio converter, cutter and track editor

Usage: ReelForge.exe [options] [files...]

  files                  Open these files (in the Convert workspace, or in
                         Cut / Tracks with --view)
  --view <name>          Workspace to open: convert, cut, tracks, split, join
  --demo                 Open Cut and Tracks with an invented sample clip
                         (made with FFmpeg in a temporary folder)
  --screenshot <png>     Save a picture of the window and quit
  --light                Light theme (for --screenshot)
  --selftest <folder>    Convert and cut sample clips in <folder>, then quit
  --version              Print the version and quit
  --help                 Show this text";

#[cfg(windows)]
fn attach_console() {
    use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    // SAFETY: attaches to the console of the program that started us, if any.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}
#[cfg(not(windows))]
fn attach_console() {}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut screenshot: Option<PathBuf> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut start = app::Start::default();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--selftest" if i + 1 < args.len() => {
                attach_console();
                selftest(PathBuf::from(&args[i + 1]));
                return Ok(());
            }
            "--screenshot" if i + 1 < args.len() => {
                screenshot = Some(PathBuf::from(&args[i + 1]));
                i += 2;
                continue;
            }
            "--view" if i + 1 < args.len() => {
                start.view = args[i + 1].to_lowercase();
                i += 2;
                continue;
            }
            "--demo" => start.demo = true,
            "--light" => start.light = true,
            "--version" | "-V" => {
                attach_console();
                println!("ReelForge {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" | "/?" => {
                attach_console();
                println!("{}", HELP);
                return Ok(());
            }
            a if a.starts_with("--") => {
                attach_console();
                eprintln!("Unknown option: {}\n\n{}", a, HELP);
                std::process::exit(2);
            }
            _ => files.push(PathBuf::from(&args[i])),
        }
        i += 1;
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("ReelForge – Convert, Cut & Edit Tracks")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([980.0, 620.0])
        .with_drag_and_drop(true)
        .with_icon(window_icon());
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions { viewport, ..Default::default() };
    #[cfg(target_os = "macos")]
    if screenshot.is_some() {
        options.event_loop_builder = Some(Box::new(|b| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            b.with_activate_ignoring_other_apps(false);
        }));
    }
    run(options, screenshot, files, start)
}

fn run(options: eframe::NativeOptions, screenshot: Option<PathBuf>, files: Vec<PathBuf>, start: app::Start) -> eframe::Result<()> {
    eframe::run_native(
        "ReelForge",
        options,
        Box::new(move |cc| {
            let mut a = app::App::new(cc, screenshot, start);
            if !files.is_empty() {
                a.open_files(files);
            }
            Ok(Box::new(a))
        }),
    )
}

fn window_icon() -> egui::IconData {
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/icon-256.png"));
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let rgba = img.into_rgba8();
            let (width, height) = rgba.dimensions();
            egui::IconData { rgba: rgba.into_raw(), width, height }
        }
        Err(_) => egui::IconData::default(),
    }
}
