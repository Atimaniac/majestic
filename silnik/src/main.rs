//! Łącznik Majestic z Ladybirdem: interfejs dla procesu Hub, sterowany przez Majestic wierszami JSON (stdin i stdout).
//! Wątki: główny rozmawia z Hubem, osobny ma okno strony, trzeci czyta polecenia. Awaria silnika nie zamyka Majestic.
mod dialogs;
mod engine;
mod hub;
#[path = "../../src/shield.rs"]
mod shield;
mod types;
mod wake;
mod window;

use engine::{Call, Engine};
use std::{io::{BufRead, Read, Write}, path::Path, sync::{OnceLock, mpsc}};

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
    let majestic = wake::Parent::of(parent);
    let (tx, rx) = mpsc::channel();
    let _ = CALLS.set(tx);
    window::create(parent)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut key = [0; 32];
    let has_key = std::env::var_os("MAJESTIC_KLUCZ").is_some();
    if has_key { std::io::stdin().lock().read_exact(&mut key).map_err(|e| format!("Majestic nie podał klucza: {e}"))?; }
    let e = Engine::connect(exe.parent().unwrap_or(Path::new(".")), args.collect(), has_key.then_some(&key));
    key.fill(0);
    std::hint::black_box(&key);
    let mut e = e?;
    std::thread::spawn(|| {
        for l in std::io::stdin().lock().split(b'\n') {
            let Ok(l) = l else { break };
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&l) {
                if v["c"] == "quit" { wake::ASKED.store(true, std::sync::atomic::Ordering::Relaxed); }
                call(Call::Command(v));
            }
        }
        call(Call::Quit);
    });
    emit(serde_json::json!({"e": "ready"}));
    for c in rx {
        if !e.take(c) { break; }
    }
    drop(e);
    if let Some(p) = majestic { p.revive(); }
    Ok(())
}
fn main() {
    // Zanim przyjdzie klucz. Hub dostaje uchwyt tego procesu, bo sam by go już nie otworzył.
    shield::close_self();
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
    std::process::exit(0);
}
