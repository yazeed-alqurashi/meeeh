// meeeh - lightweight native Windows account switcher.
// Copyright (C) 2026 meeeh contributors.
//
// This program is free software: you can redistribute it and/or modify it under
// the terms of the GNU General Public License version 3 as published by the Free
// Software Foundation. It is distributed WITHOUT ANY WARRANTY; see LICENSE.
//
// Account-switching approach informed by TcNo Account Switcher
// (https://github.com/TCNOco/TcNo-Acc-Switcher, GPL-3.0, (C) TechNobo / Wesley Pyburn).
// Platform outline icons are taken from that project.

#![windows_subsystem = "windows"]

mod app;
mod assets;
mod background;
mod backup;
mod crosshair;
mod battlenet;
mod crypto;
mod dialogs;
mod gfx;
mod images;
mod indicator;
mod paste;
mod riot;
mod steam;
mod store;
mod svgpath;
mod theme;
mod tray;
mod update;
mod ui;
mod util;
mod vdf;
mod winsys;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        // Health check a freshly installed version must pass before it is kept (no window, writes nothing).
        Some("--self-test") => std::process::exit(update::self_test_main(args.get(1).map(String::as_str).unwrap_or(""))),
        // Check and install now, without a window. Exit code: 0 up to date / not configured, 10 installed, 1 failed.
        Some("--update-now") => std::process::exit(update::cli()),
        // Started by the previous version after an update: let it exit first.
        Some("--after-update") => {
            if let Some(pid) = args.get(1).and_then(|p| p.parse().ok()) {
                update::wait_for_previous(pid);
            }
        }
        _ => {}
    }
    if let Err(e) = app::run() {
        app::fatal(&e);
    }
}
