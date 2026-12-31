//! Wznowienie po zaniku karty graficznej (reset, awaria albo instalacja sterownika).
//! Okno i silnik tracą wtedy wszystko, co trzymały w karcie, a sterownik NVIDIA potrafi zamknąć program,
//! więc gdy karta wraca, Majestic uruchamia się od nowa z tymi samymi kartami.
//! Jeśli zniknie wcześniej, uruchomi go z powrotem łącznik silnika (silnik/src/main.rs).
use crate::{app, store, web};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, ffi::c_void, sync::{Mutex, atomic::{AtomicBool, Ordering::Relaxed}}, time::{Duration, Instant}};
use windows::Win32::{Devices::DeviceAndDriverInstallation::*, System::Threading::{GetCurrentProcess, TerminateProcess}};

pub const ARG: &str = "--wznow";
const FILE: &str = "wznow.json";
/// GUID_DEVINTERFACE_DISPLAY_ADAPTER.
const DISPLAY: windows::core::GUID = windows::core::GUID::from_u128(0x5b45201d_f2f2_4f3b_85bb_30ff1f953599);
/// Sterownik potrzebuje chwili, zanim da się znowu rysować, a instalator potrafi zresetować kartę kilka razy.
const SETTLE: Duration = Duration::from_secs(2);
const YOUNG: Duration = Duration::from_secs(10);

/// Czego nie ma w zapisanej sesji.
#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Last { pub active: Option<usize>, pub max: bool }

/// Stan sprzed wznowienia, jeśli to jest wznowienie.
pub fn last() -> Option<Last> {
    let l = store::load(FILE);
    let _ = std::fs::remove_file(store::dir().join(FILE));
    std::env::args().any(|a| a == ARG).then(|| l.unwrap_or_default())
}

/// Czy karta, która zniknęła, właśnie wróciła. Nowa karta (np. ekran przez USB) niczego nie zmienia.
fn returned(gone: &mut HashSet<String>, action: CM_NOTIFY_ACTION, name: String) -> bool {
    match action {
        CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL => { gone.insert(name); false }
        CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL => gone.remove(&name),
        _ => false,
    }
}
static BUSY: AtomicBool = AtomicBool::new(false);
unsafe extern "system" fn changed(_: HCMNOTIFICATION, started: *const c_void, action: CM_NOTIFY_ACTION, data: *const CM_NOTIFY_EVENT_DATA, size: u32) -> u32 {
    static GONE: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    let name = unsafe {
        let at = &raw const (*data).u.DeviceInterface.SymbolicLink as *const u16;
        let n = (size as usize).saturating_sub(at as usize - data as usize) / 2;
        let l = std::slice::from_raw_parts(at, n);
        String::from_utf16_lossy(l.split(|c| *c == 0).next().unwrap_or(&[])).to_lowercase()
    };
    if returned(GONE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default(), action, name) && !BUSY.swap(true, Relaxed) {
        let age = unsafe { &*(started as *const Instant) }.elapsed();
        std::thread::spawn(move || {
            std::thread::sleep(SETTLE.max(YOUNG.saturating_sub(age)));
            let _ = slint::invoke_from_event_loop(|| { app::remember(); web::finish(); again(); });
            // Wątek okna mógł utknąć w sterowniku. Karty i tak zapisują się co 5 sekund.
            std::thread::sleep(Duration::from_secs(8));
            again();
        });
    }
    0
}
/// Uruchamia nową kopię i od razu kończy tę, bez sprzątania po karcie graficznej, której już nie ma.
fn again() {
    static ONCE: AtomicBool = AtomicBool::new(false);
    if ONCE.swap(true, Relaxed) { return; }
    store::flush();
    if let Ok(e) = std::env::current_exe() { let _ = std::process::Command::new(e).arg(ARG).spawn(); }
    unsafe { let _ = TerminateProcess(GetCurrentProcess(), 0); }
}
pub fn save(l: Last) { store::save(FILE, l); }

pub fn watch() {
    let mut f = CM_NOTIFY_FILTER { cbSize: size_of::<CM_NOTIFY_FILTER>() as u32, FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, ..Default::default() };
    f.u.DeviceInterface.ClassGuid = DISPLAY;
    // Powiadomienie działa do końca programu, więc jego dane też.
    let started: &'static Instant = Box::leak(Box::new(Instant::now()));
    let mut h = HCMNOTIFICATION::default();
    unsafe { let _ = CM_Register_Notification(&f, Some(started as *const _ as *const c_void), Some(changed), &mut h); }
}

#[cfg(test)]
#[test]
fn only_a_returning_card_counts() {
    let mut g = HashSet::new();
    let (gone, back) = (CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL);
    assert!(!returned(&mut g, back, "usb".into()));
    assert!(!returned(&mut g, gone, "karta".into()));
    assert!(!returned(&mut g, back, "usb".into()));
    assert!(returned(&mut g, back, "karta".into()));
    assert!(!returned(&mut g, back, "karta".into()));
}
