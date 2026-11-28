// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // A staged copy of this EXE started with --apply-update replaces the launcher and exits.
    if kaysanlauncher_lib::apply_update_from_args(&args) {
        return;
    }
    kaysanlauncher_lib::run()
}
