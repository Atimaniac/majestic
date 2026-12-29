#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod ads; mod app; mod marks; mod store; mod sync; mod vault; mod web; mod win;
slint::include_modules!();

fn main() {
    if let Some(p) = store::problem(store::dir()) { return win::error(&p); }
    // Ladybird nie dzieli profilu między dwa silniki, więc drugie uruchomienie otwiera kartę w pierwszym oknie.
    if win::handed_over() { return; }
    if let Err(e) = app::run() {
        win::error(&format!("Majestic nie może się uruchomić.\n\n{e}"));
    }
}
