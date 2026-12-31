//! Drobiazgi Windows: własna belka tytułu, okna wyboru pliku, schowek, pamięć, czas.
use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering::Relaxed};
use windows::{Win32::{Foundation::*, Graphics::Dwm::*, System::{Com::*, DataExchange::*, Memory::*, ProcessStatus::*, SystemInformation::GetLocalTime, Threading::*},
    UI::{Input::KeyboardAndMouse::SetFocus, HiDpi::*, Shell::{Common::COMDLG_FILTERSPEC, *}, WindowsAndMessaging::*}}, core::{HSTRING, PCWSTR, w}};

/// Pusty fragment belki (piksele okna), za który można przesuwać okno.
pub static DRAG: [AtomicI32; 3] = [AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0)];
static HWND_MAIN: AtomicIsize = AtomicIsize::new(0);
/// Chowa okno od razu, zanim program skończy zapisywać.
pub fn vanish() { use windows::Win32::UI::WindowsAndMessaging::*; unsafe { let _ = ShowWindow(main_hwnd(), SW_HIDE); } }
pub fn main_hwnd() -> HWND { HWND(HWND_MAIN.load(Relaxed) as *mut _) }

/// Okno główne powstało, ale może jeszcze nie być gotowe.
pub fn found(h: HWND) { HWND_MAIN.store(h.0 as isize, Relaxed); }
pub fn frame(h: HWND) {
    found(h);
    if let Some(mut f) = LOCK.get() { let _ = std::io::Write::write_all(&mut f, (h.0 as isize).to_string().as_bytes()); }
    unsafe {
        let on = 1i32;
        let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
        let _ = SetWindowSubclass(h, Some(proc), 1, 0);
        let _ = windows::Win32::System::RemoteDesktop::WTSRegisterSessionNotification(h, windows::Win32::System::RemoteDesktop::NOTIFY_FOR_THIS_SESSION);
        let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}
unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    unsafe {
        let edge = || { let d = GetDpiForWindow(h); GetSystemMetricsForDpi(SM_CYSIZEFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d) };
        let framed = GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_THICKFRAME.0 != 0;
        match m {
            WM_NCCALCSIZE if w.0 != 0 && framed => {
                let r = &mut (*(l.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
                let top = r.top;
                let res = DefSubclassProc(h, m, w, l);
                r.top = if IsZoomed(h).as_bool() { top + edge() } else { top };
                return res;
            }
            WM_NCHITTEST if framed => {
                let res = DefSubclassProc(h, m, w, l);
                if res.0 as u32 != HTCLIENT { return res; }
                let mut p = POINT { x: (l.0 & 0xffff) as i16 as i32, y: (l.0 >> 16 & 0xffff) as i16 as i32 };
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(h, &mut p);
                if !IsZoomed(h).as_bool() && p.y < edge() * 2 / 3 { return LRESULT(HTTOP as isize); }
                let [x0, x1, y1] = [DRAG[0].load(Relaxed), DRAG[1].load(Relaxed), DRAG[2].load(Relaxed)];
                if p.y < y1 && p.x >= x0 && p.x < x1 { return LRESULT(HTCAPTION as isize); }
                return res;
            }
            // Strona ma własne okno, więc po kliknięciu w interfejs klawiatura musi do niego wrócić.
            WM_LBUTTONDOWN | WM_RBUTTONDOWN => { let _ = SetFocus(Some(h)); }
            WM_COPYDATA => {
                let c = &*(l.0 as *const COPYDATASTRUCT);
                if c.dwData != HANDOVER || c.cbData > 1 << 16 { return LRESULT(0); }
                let b = if c.cbData == 0 { &[][..] } else { std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize) };
                let urls: Vec<String> = String::from_utf8_lossy(b).lines().map(Into::into).collect();
                if IsIconic(h).as_bool() { let _ = ShowWindow(h, SW_RESTORE); }
                let _ = SetForegroundWindow(h);
                let _ = slint::invoke_from_event_loop(move || crate::app::outside(&urls));
                return LRESULT(1);
            }
            // Win+L i przełączenie użytkownika.
            WM_WTSSESSION_CHANGE if w.0 as u32 == WTS_SESSION_LOCK => { let _ = slint::invoke_from_event_loop(|| crate::app::close_vault("Sejf zamknął się razem z ekranem.")); }
            WM_NCDESTROY => { let _ = RemoveWindowSubclass(h, Some(proc), 1); }
            _ => {}
        }
        DefSubclassProc(h, m, w, l)
    }
}
const HANDOVER: usize = 0x4d4a;
static LOCK: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
/// Czy adresy przejęło okno Majestic, które już działa na tym profilu.
pub fn handed_over() -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    let p = crate::store::dir().join("okno.txt");
    for _ in 0..60 {
        match std::fs::OpenOptions::new().write(true).create(true).truncate(true).share_mode(1).open(&p) {
            Ok(f) => { let _ = LOCK.set(f); return false; }
            // Tylko błąd współdzielenia znaczy, że plik trzyma inne okno.
            Err(e) if e.raw_os_error() != Some(32) => return false,
            _ => {}
        }
        if let Some(h) = std::fs::read_to_string(&p).ok().and_then(|t| t.parse::<isize>().ok()) {
            let t = std::env::args().skip(1).filter(|a| !a.starts_with('-')).collect::<Vec<_>>().join("\n");
            let c = COPYDATASTRUCT { dwData: HANDOVER, cbData: t.len() as u32, lpData: t.as_ptr() as _ };
            let mut r = 0usize;
            unsafe {
                let h = HWND(h as *mut _);
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(0), LPARAM(&c as *const _ as isize), SMTO_ABORTIFHUNG, 2000, Some(&mut r));
            }
            if r == 1 { return true; }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    error("Majestic już działa, ale nie odpowiada.");
    true
}
/// Odświeżanie ekranu, na którym jest okno.
pub fn refresh_rate() -> u32 {
    use windows::Win32::Graphics::Gdi::*;
    unsafe {
        let mut i = MONITORINFOEXW::default();
        i.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let mut d = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        let ok = GetMonitorInfoW(MonitorFromWindow(main_hwnd(), MONITOR_DEFAULTTONEAREST), &mut i as *mut _ as *mut _).as_bool()
            && EnumDisplaySettingsW(PCWSTR(i.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut d).as_bool();
        if ok && d.dmDisplayFrequency > 1 { d.dmDisplayFrequency } else { 60 }
    }
}
pub fn focus() { unsafe { let _ = SetFocus(Some(main_hwnd())); } }

pub fn pick_file(title: &str, name: &str, ext: &str) -> Option<std::path::PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (n, e) = (HSTRING::from(name), HSTRING::from(ext));
        d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(e.as_ptr()) }]).ok()?;
        d.SetTitle(&HSTRING::from(title)).ok()?;
        d.Show(Some(main_hwnd())).ok()?;
        let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(Into::into)
    }
}
pub fn shell(file: &str, args: &str) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(file), &HSTRING::from(args), None, SW_SHOWNORMAL); }
}

/// Ciemne menu, tak jak w Eksploratorze. Windows udostępnia to tylko pod numerem funkcji.
pub fn dark_menus() {
    use windows::Win32::System::LibraryLoader::*;
    unsafe {
        let Ok(m) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        if let Some(f) = GetProcAddress(m, windows::core::PCSTR(135 as *const u8)) {
            let f: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            f(1);
        }
    }
}
/// Rozwija menu przy kursorze i zwraca numer wybranej pozycji (od 1) albo 0. Pusty tekst to kreska.
pub fn menu(items: &[String]) -> usize {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        for (i, t) in items.iter().enumerate() {
            let _ = if t.is_empty() { AppendMenuW(m, MF_SEPARATOR, 0, None) } else { AppendMenuW(m, MF_STRING, i + 1, &HSTRING::from(t.replace('&', "&&"))) };
        }
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(main_hwnd());
        let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, None, main_hwnd(), None);
        let _ = DestroyMenu(m);
        r.0.max(0) as usize
    }
}
/// Szerokość tekstów na pasku zakładek w pikselach logicznych.
pub fn text_widths(texts: &[&str]) -> Vec<f32> {
    use windows::Win32::Graphics::Gdi::*;
    unsafe {
        let dc = CreateCompatibleDC(None);
        // Dziesięciokrotny krój, żeby zaokrąglenia nie ucinały ostatniej litery.
        let f = CreateFontW(-120, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI Variable Text"));
        let old = SelectObject(dc, f.into());
        let v = texts.iter().map(|t| { let u: Vec<u16> = t.encode_utf16().collect(); let mut s = SIZE::default(); let _ = GetTextExtentPoint32W(dc, &u, &mut s); s.cx as f32 / 10.0 }).collect();
        SelectObject(dc, old);
        let _ = DeleteObject(f.into());
        let _ = DeleteDC(dc);
        v
    }
}
/// Kopiuje tekst poza historią schowka. Zwraca numer, po którym można go potem bezpiecznie wyczyścić.
pub fn copy_secret(t: &str) -> u32 {
    unsafe {
        if OpenClipboard(Some(main_hwnd())).is_err() { return 0; }
        let _ = EmptyClipboard();
        let put = |fmt: u32, b: &[u8]| {
            if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, b.len()) {
                let p = GlobalLock(g) as *mut u8;
                if !p.is_null() { std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len()); let _ = GlobalUnlock(g); let _ = SetClipboardData(fmt, Some(HANDLE(g.0))); }
            }
        };
        let u: Vec<u8> = t.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        put(13, &u);
        for f in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard")] { put(RegisterClipboardFormatW(f), &[0; 4]); }
        let _ = CloseClipboard();
        GetClipboardSequenceNumber()
    }
}
pub fn clear_clipboard(seq: u32) {
    unsafe { if seq != 0 && GetClipboardSequenceNumber() == seq && OpenClipboard(Some(main_hwnd())).is_ok() { let _ = EmptyClipboard(); let _ = CloseClipboard(); } }
}

/// Prywatna pamięć procesów w MB (tak jak w Menedżerze zadań).
pub fn memory(pids: &[u32]) -> u64 {
    pids.iter().filter_map(|&p| unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p).ok()?;
        let mut c = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
        let r = GetProcessMemoryInfo(h, &mut c as *mut _ as *mut _, c.cb);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(c.PrivateWorkingSetSize as u64)
    }).sum::<u64>() >> 20
}

/// Zajęta część pamięci RAM komputera, w procentach.
pub fn ram_used() -> u32 {
    use windows::Win32::System::SystemInformation::*;
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { let _ = GlobalMemoryStatusEx(&mut m); }
    m.dwMemoryLoad
}

/// (zegar, data) po polsku.
pub fn clock() -> (String, String) {
    let t = unsafe { GetLocalTime() };
    const D: [&str; 7] = ["niedziela", "poniedziałek", "wtorek", "środa", "czwartek", "piątek", "sobota"];
    const M: [&str; 12] = ["stycznia", "lutego", "marca", "kwietnia", "maja", "czerwca", "lipca", "sierpnia", "września", "października", "listopada", "grudnia"];
    (format!("{:02}:{:02}", t.wHour, t.wMinute), format!("{}, {} {}", D[t.wDayOfWeek as usize % 7], t.wDay, M[(t.wMonth as usize + 11) % 12]))
}
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let (e, yo) = (y.div_euclid(400), y.rem_euclid(400));
    e * 146097 + yo * 365 + yo / 4 - yo / 100 + (153 * ((m + 9) % 12) + 2) / 5 + d - 1 - 719468
}
/// Czas lokalny z sekund UTC, np. "29.12 14:05".
pub fn when(t: i64) -> String {
    let l = unsafe { GetLocalTime() };
    let local = days(l.wYear as i64, l.wMonth as i64, l.wDay as i64) * 86400 + l.wHour as i64 * 3600 + l.wMinute as i64 * 60 + l.wSecond as i64;
    let off = ((local - crate::store::now()) as f64 / 900.0).round() as i64 * 900;
    let s = t + off;
    let z = s.div_euclid(86400) + 719468;
    let (e, doe) = (z.div_euclid(146097), z.rem_euclid(146097));
    let _ = e;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let sec = s.rem_euclid(86400);
    format!("{:02}.{:02} {:02}:{:02}", doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 }, sec / 3600, sec % 3600 / 60)
}
#[cfg(test)]
#[test]
fn dates() {
    assert_eq!(days(1970, 1, 1), 0);
    assert_eq!(days(2026, 12, 29), 20816);
    assert_eq!(when(crate::store::now())[6..11], clock().0);
}
pub fn error(t: &str) { unsafe { MessageBoxW(None, &HSTRING::from(t), w!("Majestic"), MB_OK | MB_ICONERROR); } }
