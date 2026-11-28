// Windows release builds start as the GUI subsystem, eliminating the
// console black window at launch (debug keeps the console for logs)
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// Thin shell: logic lives in lib.rs (desktop shell Phase 7, direct core
// path without crossing the wasm boundary)
fn main() {
    sandtable_desktop_lib::run()
}
