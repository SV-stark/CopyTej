// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Handle Velopack install/update/uninstall lifecycle hooks before starting GPUI/Tokio.
    velopack::VelopackApp::build().run();

    copytej_app_lib::run()
}
