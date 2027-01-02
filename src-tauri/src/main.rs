// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // A staged copy of this EXE started with --apply-update replaces the launcher and exits.
    if kaysanlauncher_lib::apply_update_from_args(&args) {
        return;
    }
    // Started by the closing launcher to compress combat logs in the background.
    if kaysanlauncher_lib::compress_logs_from_args(&args) {
        return;
    }
    kaysanlauncher_lib::run()
}
