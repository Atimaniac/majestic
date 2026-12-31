//! Silnik stron: osobny proces majestic-silnik.exe (Ladybird), z którym rozmawiamy wierszami JSON.
//! Awaria silnika nie zamyka przeglądarki.
use crate::{ads, app::{self, act, note, refresh, with}, win};
use serde_json::{Value, json};
use std::{cell::RefCell, io::{BufRead, BufReader, PipeWriter, Write}, os::windows::io::{AsRawHandle, OwnedHandle}, path::PathBuf, time::Duration};
use windows::Win32::{Foundation::{HANDLE, RECT, WAIT_OBJECT_0}, System::Threading::{CREATE_NO_WINDOW, TerminateProcess, WaitForSingleObject}};

struct Proc { child: OwnedHandle, out: PipeWriter, turn: u32, lists: bool, shown: u64, rect: (RECT, f32), pids: Vec<u32> }
thread_local! { static P: RefCell<(Option<Proc>, u32)> = const { RefCell::new((None, 0)) }; }

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Event {
    e: String, v: u64, tab: i32, new: u64, url: String, title: String, text: String, path: String, px: String,
    loading: bool, back: bool, fwd: bool, audio: bool, on: bool, active: bool, private: bool, ctrl: bool, shift: bool, alt: bool,
    blocked: u32, n: u32, w: u32, h: u32, vk: u32, id: u64, got: i64, all: i64, st: i32, p: Vec<u32>,
}

fn exe() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MAJESTIC_SILNIK_EXE") { return Some(p.into()); }
    let p = std::env::current_exe().ok()?.parent()?.join("silnik").join("bin").join("majestic-silnik.exe");
    p.exists().then_some(p)
}
pub fn running() -> bool { P.with_borrow(|p| p.0.is_some()) }
/// Silnik wstał, zanim pobrały się listy osłony (tylko przy pierwszym uruchomieniu).
pub fn without_lists() -> bool { P.with_borrow(|p| p.0.as_ref().is_some_and(|p| !p.lists)) }

fn start() -> Result<(), String> {
    if running() { return Ok(()); }
    let exe = exe().ok_or("Brak silnika stron: folder silnik obok Majestic.exe.")?;
    let (gpu, lists) = with(|a| (a.gpu_on, if a.set.ads { ads::paths(a.set.cookies) } else { vec![] }));
    let key = crate::keys::get()?;
    let mut args = vec![(win::main_hwnd().0 as usize).to_string(), format!("--profile-path={}", crate::store::dir().join("ladybird").display())];
    if !gpu { args.push("--force-cpu-painting".into()); }
    args.extend(lists.iter().map(|l| format!("--content-blocker-list={}", l.display())));
    let mut env = vec![("MAJESTIC_KLUCZ", "stdin".into())];
    env.push(("MAJESTIC_CRLITE", crate::crl::folder().into()));
    // Tym łącznik uruchomi Majestic z powrotem, gdyby zamknął go sterownik karty.
    if let Ok(e) = std::env::current_exe() { env.push(("MAJESTIC_EXE", e.into())); }
    // Przez to połączenie silnik podpisuje sesje przypięte do tego komputera.
    let signer = crate::guard::for_engine(key);
    env.push(("MAJESTIC_PODPIS", signer.as_ref().map_or(0, |h| h.as_raw_handle() as usize).to_string().into()));
    let failed = |e: std::io::Error| format!("Silnik stron nie wstał: {e}");
    let log = match std::env::var_os("MAJESTIC_LOG").and_then(|p| std::fs::File::create(p).ok()) { Some(f) => f, None => std::fs::File::options().write(true).open("NUL").map_err(failed)? };
    let (theirs_in, mut out) = std::io::pipe().map_err(failed)?;
    let (input, theirs_out) = std::io::pipe().map_err(failed)?;
    let child = crate::shield::spawn(&exe, &args, &env, [theirs_in.as_raw_handle(), theirs_out.as_raw_handle(), log.as_raw_handle()].map(HANDLE), CREATE_NO_WINDOW).map_err(failed)?;
    // Końce rur, które dostał łącznik. Otwarte tutaj ukryłyby jego koniec.
    drop((theirs_in, theirs_out, signer));
    // Pierwszych 32 bajtów łącznik oczekuje przed uruchomieniem silnika.
    out.write_all(&key[..]).map_err(|e| format!("Silnik stron nie przyjął klucza: {e}"))?;
    let turn = P.with_borrow_mut(|p| { p.1 += 1; p.0 = Some(Proc { child, out, turn: p.1, lists: !lists.is_empty(), shown: 0, rect: (RECT::default(), 0.0), pids: vec![] }); p.1 });
    std::thread::spawn(move || {
        for l in BufReader::new(input).lines() {
            let Ok(l) = l else { break };
            let Ok(e) = serde_json::from_str::<Event>(&l) else { continue };
            if e.e == "end" { break; }
            let _ = slint::invoke_from_event_loop(move || if current(turn) { on(e) });
        }
        let _ = slint::invoke_from_event_loop(move || if current(turn) { stop(); app::failed(None) });
    });
    let dark = with(|a| a.set.dark);
    send(json!({"c": "dark", "on": dark}));
    shield();
    rules();
    // Silnik robi to przed wczytaniem pierwszej strony. Restart w trakcie pracy niczego nie czyści.
    static CLEARED: std::sync::Once = std::sync::Once::new();
    CLEARED.call_once(|| if with(|a| a.set.forget) && !std::env::args().any(|a| a == crate::wake::ARG) { forget(); });
    app::show_active();
    Ok(())
}
fn current(turn: u32) -> bool { P.with_borrow(|p| p.0.as_ref().is_some_and(|p| p.turn == turn)) }
pub fn send(v: Value) {
    P.with_borrow_mut(|p| if let Some(p) = &mut p.0 { let _ = p.out.write_all(format!("{v}\n").as_bytes()); });
}
/// Uruchamia silnik przed pierwszą stroną. Bez list osłony czeka, bo z nimi musiałby wstawać drugi raz.
pub fn warm() {
    if !with(|a| a.set.ads && ads::paths(a.set.cookies).is_empty()) && let Err(e) = start() { note(&e); }
}
/// Zamyka silnik. Zerwane połączenie samo każe mu skończyć pracę.
pub fn stop() {
    if let Some(mut p) = P.with_borrow_mut(|p| p.0.take()) {
        let _ = p.out.write_all(b"{\"c\":\"quit\"}\n");
        drop(p.out);
        std::thread::spawn(move || { std::thread::sleep(Duration::from_secs(5)); unsafe { let _ = TerminateProcess(HANDLE(p.child.as_raw_handle()), 1); } });
    }
}
/// Zamyka silnik i czeka, aż odda profil następnemu.
pub fn finish() {
    let Some(mut p) = P.with_borrow_mut(|p| p.0.take()) else { return };
    let _ = p.out.write_all(b"{\"c\":\"quit\"}\n");
    drop(p.out);
    for _ in 0..30 {
        if unsafe { WaitForSingleObject(HANDLE(p.child.as_raw_handle()), 0) } == WAIT_OBJECT_0 { return; }
        std::thread::sleep(Duration::from_millis(100));
    }
    unsafe { let _ = TerminateProcess(HANDLE(p.child.as_raw_handle()), 1); }
}
pub fn restart() {
    if !running() { return; }
    stop();
    app::forget_views();
}

pub fn open(id: i32, url: &str) {
    if let Err(e) = start() { app::failed(Some(id)); note(&e); return; }
    let private = with(|a| a.tab(id).is_some_and(|t| t.private));
    // Bez karty graficznej każdą klatkę maluje procesor, więc 60 na sekundę wystarczy.
    let hz = if with(|a| a.gpu_on) { win::refresh_rate() } else { win::refresh_rate().min(60) };
    send(json!({"c": "new", "tab": id, "url": url, "private": private, "hz": hz}));
}
/// Polecenie dla jednej karty, np. „reload” albo „destroy”.
pub fn tell(view: u64, c: &str) { send(json!({"c": c, "v": view})); }
pub fn navigate(view: u64, url: &str) { send(json!({"c": "load", "v": view, "url": url})); }
pub fn find(view: u64, q: &str) { send(json!({"c": "find", "v": view, "q": q})); }
pub fn find_step(view: u64, n: i32) { send(json!({"c": "find-step", "v": view, "n": n})); }
pub fn mute(view: u64, on: bool) { send(json!({"c": "mute", "v": view, "on": on})); }
pub fn step(view: u64, n: i32) { send(json!({"c": "go", "v": view, "n": n})); }
pub fn run(view: u64, js: &str) { send(json!({"c": "js", "v": view, "js": js})); }
pub fn dark(view: u64, on: bool) { send(json!({"c": "dark", "v": view, "on": on})); }
/// Pokazuje stronę karty w podanym miejscu okna, a przy zerze chowa okno stron.
pub fn show(view: u64, r: RECT, dpr: f32) {
    let (moved, other) = P.with_borrow_mut(|p| match &mut p.0 {
        Some(p) => { let x = (p.rect != (r, dpr), p.shown != view); p.rect = (r, dpr); p.shown = view; x }
        None => (false, false),
    });
    if moved { send(json!({"c": "rect", "x": r.left, "y": r.top, "w": r.right - r.left, "h": r.bottom - r.top, "dpr": dpr})); }
    if other { tell(view, "show"); }
}
/// Osłona i lista stron, na których użytkownik ją wyłączył.
pub fn shield() {
    let (on, off) = with(|a| (a.set.ads, a.set.shield_off.clone()));
    let off: Vec<String> = off.iter().flat_map(|h| [h.clone(), format!("www.{h}")]).collect();
    send(json!({"c": "set", "s": {"contentBlockers": {"enabled": on, "disabledSites": off}}}));
}
/// Serwery DNS przez HTTPS, w kolejności z ustawień po „Windows”.
const DNS: [&str; 2] = ["1.1.1.1", "9.9.9.9"];
fn dns(choice: i32) -> Value {
    // Nazwy z sieci domowej zna tylko router, więc pyta o nie Windows.
    let local = ["local", "lan", "home", "internal", "localdomain", "home.arpa"];
    match usize::try_from(choice - 1).ok().and_then(|i| DNS.get(i)) {
        Some(s) => json!({"mode": "custom", "server": s, "port": 443, "type": "https", "path": "/dns-query", "auto": false, "dnssec": false, "exceptions": local}),
        None => json!({"mode": "system"}),
    }
}
/// Tylko HTTPS, sygnał prywatności i DNS.
pub fn rules() {
    let (gpc, d, https, ok) = with(|a| (a.set.gpc, a.set.dns, a.set.https, a.set.http_ok.iter().chain(&a.http_once).cloned().collect::<Vec<_>>()));
    send(json!({"c": "set", "s": {"globalPrivacyControl": gpc, "dnsSettings": dns(d)}}));
    send(json!({"c": "set", "s": {"majestic": {"httpsOnly": https, "httpAllowed": ok}}}));
}
/// Usuwa ciasteczka i dane wszystkich stron poza zachowanymi.
pub fn forget() {
    let keep = with(|a| a.set.keep.clone());
    send(json!({"c": "set", "s": {"majestic": {"clearExcept": keep}}}));
}
/// Procesy silnika z poprzedniego pytania; od razu zadaje następne.
pub fn pids() -> Vec<u32> {
    if running() { send(json!({"c": "pids"})); }
    P.with_borrow(|p| p.0.as_ref().map(|p| p.pids.clone()).unwrap_or_default())
}

fn on(e: Event) {
    let id = with(|a| a.tabs.iter().find(|t| t.view != 0 && t.view == e.v).map(|t| t.id));
    match e.e.as_str() {
        "new" => {
            let ok = with(|a| a.tab(e.tab).map(|t| t.view = e.v).is_some());
            // Kartę mogło się już zamknąć, zanim silnik ją utworzył.
            if !ok { tell(e.v, "destroy"); return; }
            // Uśpiona albo wznowiona karta zostaje cicha.
            if with(|a| a.tab(e.tab).is_some_and(|t| t.muted)) { mute(e.v, true); }
            app::show_active();
            app::focus_page();
        }
        "popup" => { let p = with(|a| id.and_then(|i| a.tab(i)).is_some_and(|t| t.private)); app::adopt(e.new, p, e.active); }
        "open" => { let i = app::new_tab(&e.url, e.private, e.active); if e.active { open(i, &e.url); } }
        "download" => app::download(e.id, &e.path, e.got, e.all, e.st),
        "pids" => P.with_borrow_mut(|p| if let Some(p) = &mut p.0 { p.pids = e.p; }),
        "note" => note(&e.text),
        "key" => {
            let k = match e.vk { 9 => "tab".into(), 0x74 => "f5".into(), 0x7a => "f11".into(), 0x25 => "left".into(), 0x27 => "right".into(), 0x72 => "f3".into(), v => char::from_u32(v).map(|c| c.to_ascii_lowercase().to_string()).unwrap_or_default() };
            if let Some((a, n)) = app::shortcut(&k, e.ctrl, e.shift, e.alt) { act(a, n); }
        }
        _ => if let Some(id) = id { page(id, e); }
    }
}
fn page(id: i32, e: Event) {
    match e.e.as_str() {
        "state" => with(|a| if let Some(t) = a.tab(id) {
            if real(&e.url) { t.url = e.url; }
            t.title = e.title; t.loading = e.loading; t.back = e.back; t.fwd = e.fwd; t.audio = e.audio;
        }),
        "url" => with(|a| if let Some(t) = a.tab(id) && real(&e.url) { t.url = e.url; a.dirty = true; }),
        "title" => with(|a| { if let Some(t) = a.tab(id) { t.title = e.title; } if a.tab(id).is_some_and(|t| !t.loading) { a.visit(id); } }),
        "start" => with(|a| if let Some(t) = a.tab(id) { t.loading = true; }),
        "done" => { with(|a| { if let Some(t) = a.tab(id) { t.loading = false; } a.visit(id); }); app::find_again(id); }
        "icon" => { let i = icon(&e); with(|a| if let Some(t) = a.tab(id) { t.icon = i; }); if e.w <= 64 { app::keep_icon(id, e.w, e.h, &e.px); } }
        "blocked" => with(|a| if let Some(t) = a.tab(id) {
            let more = e.n.saturating_sub(t.blocked);
            t.blocked = e.n;
            if more > 0 { a.set.blocked_total += more as u64; a.dirty = true; }
        }),
        "found" => app::found(e.v, e.n, e.all),
        "hover" => app::status(&e.url),
        "crash" => app::failed(Some(id)),
        "http" => app::allow_http(id, &e.url),
        "close" => act("tab-close", id),
        "activate" => act("tab", id),
        "full" => app::fullscreen(e.on),
        _ => return,
    }
    refresh();
}
fn real(u: &str) -> bool { !u.is_empty() && u != "about:blank" }
fn icon(e: &Event) -> Option<slint::Image> {
    use base64::Engine as _;
    let px = base64::engine::general_purpose::STANDARD.decode(&e.px).ok()?;
    if e.w == 0 || e.w > 256 || e.h > 256 || px.len() != (e.w * e.h * 4) as usize { return None; }
    Some(slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&px, e.w, e.h)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn events() {
        let e: Event = serde_json::from_str(r#"{"e":"icon","v":3,"w":1,"h":1,"px":"AQID/w=="}"#).unwrap();
        assert!(e.v == 3 && icon(&e).is_some());
        assert!(icon(&Event { w: 2, ..e }).is_none());
        assert!(dns(0)["mode"] == "system" && dns(9)["mode"] == "system" && dns(-1)["mode"] == "system");
        assert!(dns(1)["server"] == "1.1.1.1" && dns(2)["server"] == "9.9.9.9");
        assert!(!real("about:blank") && real("https://a.pl/"));
        assert!(serde_json::from_str::<Event>(r#"{"e":"state","v":1,"zoom":1.0,"nowe_pole":[1]}"#).is_ok());
    }
}
