#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if odev_desk_lib::command_line() {
        return;
    }
    odev_desk_lib::run()
}
