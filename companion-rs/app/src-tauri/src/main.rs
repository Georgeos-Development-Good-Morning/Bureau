// A tray app has no console: without this Windows attaches a conhost.exe to it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    bureau_app::run()
}
