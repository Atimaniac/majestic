//! Łącznik Majestic z Ladybirdem: interfejs dla procesu Hub, sterowany przez Majestic wierszami JSON (stdin i stdout).
//! Wątki: główny rozmawia z Hubem, osobny ma okno strony, trzeci czyta polecenia. Awaria silnika nie zamyka Majestic.
mod dialogs;
mod engine;
mod hub;
mod types;
mod window;

use engine::{Call, Engine};
use std::{io::{BufRead, Write}, path::Path, sync::{OnceLock, mpsc}};

static CALLS: OnceLock<mpsc::Sender<Call>> = OnceLock::new();
/// Oddaje pracę głównemu wątkowi, który rozmawia z Hubem.
pub fn call(c: Call) { if let Some(t) = CALLS.get() { let _ = t.send(c); } }
pub fn emit(v: serde_json::Value) {
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(format!("{v}\n").as_bytes());
    let _ = o.flush();
}

/// Argumenty: uchwyt okna Majestic, potem opcje dla Huba.
fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let parent = args.next().ok_or("Ten program uruchamia Majestic.")?.parse::<usize>().unwrap_or(0);
    let (tx, rx) = mpsc::channel();
    let _ = CALLS.set(tx);
    window::create(parent)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut e = Engine::connect(exe.parent().unwrap_or(Path::new(".")), args.collect())?;
    std::thread::spawn(|| {
        for l in std::io::stdin().lock().split(b'\n') {
            let Ok(l) = l else { break };
            if let Ok(v) = serde_json::from_slice(&l) { call(Call::Command(v)); }
        }
        call(Call::Quit);
    });
    emit(serde_json::json!({"e": "ready"}));
    for c in rx {
        if !e.take(c) { break; }
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
    std::process::exit(0);
}
