#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod ads; mod app; mod cipher; mod crl; mod gpu; mod guard; mod keys; mod marks; mod shield; mod store; mod sync; mod vault; mod wake; mod web; mod win;
slint::include_modules!();

/// Plik w folderze danych, które otworzy tylko Majestic ze strażnikiem.
const MARK: &str = "straznik.txt";

fn main() {
    // Proces silnika, który nie wstanie, ma się zakończyć, a nie wisieć na okienku Windows z kodem błędu.
    { use windows::Win32::System::Diagnostics::Debug::*; unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX); } }
    let guarded = match guard::config() {
        Some(c) => match c.and_then(guard::enter) {
            Ok(true) => true,
            Ok(false) => return,
            Err(e) => return win::error(&e),
        },
        None => false,
    };
    if let Some(p) = store::problem(store::dir()) { return win::error(&p); }
    // Ladybird nie dzieli profilu między dwa silniki, więc drugie uruchomienie otwiera kartę w pierwszym oknie.
    if win::handed_over() { return; }
    shield::close_self();
    gpu::prepare();
    let mark = store::dir().join(MARK);
    if guarded {
        if let Err(e) = std::fs::write(&mark, "Ten folder należy do Majestic zainstalowanego w Program Files.").map_err(|e| e.to_string()).and_then(|_| vault::take_over()) { return win::error(&e); }
    } else if mark.exists() {
        return win::error("Te dane należą do Majestic zainstalowanego w Program Files i tylko on je otworzy. Uruchom go z menu Start.");
    }
    keys::prepare();
    if let Err(e) = app::run() {
        win::error(&format!("Majestic nie może się uruchomić.\n\n{e}"));
    }
}
