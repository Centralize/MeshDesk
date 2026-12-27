// open as a normal window app on Windows, never with a terminal behind it
// (debug builds too; only the test runner keeps its console)
#![cfg_attr(not(test), windows_subsystem = "windows")]
// a few protocol fields are decoded for completeness but not shown yet
#![allow(dead_code)]
//! Mesh Desk: a desktop client for ESP32 LoRa radios running MeshCore
//! companion firmware (USB serial, WiFi or Bluetooth), with a built-in demo
//! radio.
//!
//! Options:
//!   --screenshot <file.png>   draw ~120 frames, save the window as PNG, exit
//!   --demo                    connect to the built-in demo radio at start
//!   --mode <usb|wifi|bluetooth|demo>   pick this tab on the connect screen
//!   --scan                    look for Bluetooth radios right away
//!   --page <chats|nodes|radio|log>   open this page once connected
//!   --chat <name>             open the chat with this contact once connected
//!   --send <text>             send this text in the open chat (for checks)

mod app;
mod ble;
mod book;
mod client;
mod demo;
mod link;
mod protocol;
mod store;
mod theme;

use app::{MeshApp, Options, Page};
use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;

fn main() -> eframe::Result {
    let mut opts =
        Options { screenshot: None, demo: false, mode: None, scan: false, page: None, storage: false, chat: None, send: None };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--screenshot" => opts.screenshot = args.next().map(PathBuf::from),
            "--demo" => opts.demo = true,
            "--mode" => opts.mode = args.next(),
            "--scan" => opts.scan = true,
            "--chat" => opts.chat = args.next(),
            "--send" => opts.send = args.next(),
            "--page" => {
                opts.page = match args.next().as_deref() {
                    Some("nodes") => Some(Page::Nodes),
                    Some("radio") => Some(Page::Radio),
                    Some("storage") => {
                        opts.storage = true;
                        Some(Page::Radio)
                    }
                    Some("log") => Some(Page::Log),
                    _ => Some(Page::Chats),
                }
            }
            _ => {}
        }
    }

    let shot = opts.screenshot.is_some();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Mesh Desk")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([960.0, 600.0])
        .with_icon(Arc::new(theme::icon()));
    if shot {
        // never steal focus from what the person is doing
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }

    #[allow(unused_mut)]
    let mut native = eframe::NativeOptions { viewport, ..Default::default() };
    #[cfg(target_os = "macos")]
    if shot {
        native.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            builder.with_activate_ignoring_other_apps(false);
        }));
    }

    eframe::run_native("Mesh Desk", native, Box::new(move |cc| Ok(Box::new(MeshApp::new(cc, opts)))))
}
