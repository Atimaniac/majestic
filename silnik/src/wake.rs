//! Powrót Majestic, który zniknął bez pożegnania. Program, który rysuje kartą graficzną, może zniknąć razem z nią, gdy sterownik się zresetuje.
use std::{ffi::OsString, os::windows::process::CommandExt, process::Command, sync::atomic::{AtomicBool, Ordering::Relaxed}, time::Duration};
use windows::Win32::{Foundation::*, System::Threading::*, UI::WindowsAndMessaging::*};

/// Majestic sam poprosił o koniec.
pub static ASKED: AtomicBool = AtomicBool::new(false);
/// Program, który znika zaraz po starcie, znikałby w kółko (w sekundach).
const YOUNG: u64 = 20;

pub struct Parent { process: HANDLE, exe: OsString }
impl Parent {
    pub fn of(window: usize) -> Option<Self> {
        let exe = std::env::var_os("MAJESTIC_EXE")?;
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(HWND(window as *mut _), Some(&mut pid));
            Some(Self { process: OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?, exe })
        }
    }
    /// Uruchamia Majestic ponownie, jeśli skończył się awarią.
    pub fn revive(self) {
        if ASKED.load(Relaxed) { return; }
        let (mut code, mut age) = (0, 0);
        unsafe {
            if WaitForSingleObject(self.process, 3000) != WAIT_OBJECT_0 || GetExitCodeProcess(self.process, &mut code).is_err() { return; }
            let mut t = [FILETIME::default(); 4];
            let [a, b, c, d] = &mut t;
            if GetProcessTimes(self.process, a, b, c, d).is_ok() {
                let n = |t: &FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
                age = n(b).saturating_sub(n(a)) / 10_000_000;
            }
            eprintln!("Majestic zniknął: kod {code:#x}, działał {age} s");
            if GetSystemMetrics(SM_SHUTTINGDOWN) != 0 { return; }
        }
        if !failed(code, age) { return; }
        // Karta mogła jeszcze nie wrócić, a bez niej nie da się otworzyć okna.
        std::thread::sleep(Duration::from_secs(3));
        let _ = Command::new(self.exe).arg("--wznow").creation_flags(DETACHED_PROCESS.0).spawn();
    }
}
/// Zero to zwykły koniec, a jeden to zamknięcie w Menedżerze zadań.
fn failed(code: u32, age: u64) -> bool { code > 1 && age >= YOUNG }

#[cfg(test)]
#[test]
fn only_failures_bring_it_back() {
    assert!(failed(0xC000_0409, 60));
    assert!(!failed(0, 60) && !failed(1, 60) && !failed(0xC000_0409, 3));
}
