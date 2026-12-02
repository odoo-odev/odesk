#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if odesk_lib::command_line() {
        return;
    }
    odesk_lib::run()
}
