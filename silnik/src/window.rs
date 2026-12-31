//! Okno strony wewnątrz okna Majestic: obraz, mysz, klawiatura i schowek. Działa we własnym wątku.
use crate::{Call, call, emit, types::*};
use std::{cell::RefCell, sync::{Mutex, atomic::{AtomicIsize, AtomicUsize, Ordering::Relaxed}, mpsc}};
use windows::{Win32::{Foundation::*, Graphics::Gdi::*, System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*, Ole::CF_UNICODETEXT, SystemServices::*}, UI::{Controls::WM_MOUSELEAVE, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*}}, core::{PCWSTR, w}};

pub const ALT: u32 = 1;
pub const CTRL: u32 = 2;
pub const SHIFT: u32 = 4;
pub const SUPER: u32 = 8;
pub const KEYPAD: u32 = 16;
const PRIMARY: u8 = 1;
const SECONDARY: u8 = 2;
const MIDDLE: u8 = 4;
pub const BACK: u8 = 8;
pub const FORWARD: u8 = 16;
pub const PLUS: u8 = 0x6a;
pub const MINUS: u8 = 0x6b;
pub const EQUAL: u8 = 0x81;

static WINDOW: AtomicUsize = AtomicUsize::new(0);
static CURSOR: AtomicIsize = AtomicIsize::new(0);
const RUN: u32 = WM_APP + 1;
pub fn handle() -> HWND { HWND(WINDOW.load(Relaxed) as *mut _) }
fn cursor_handle() -> Option<HCURSOR> { Some(CURSOR.load(Relaxed)).filter(|c| *c != 0).map(|c| HCURSOR(c as *mut _)) }

type Job = Box<dyn FnOnce() + Send>;
/// Wykonuje pracę w wątku okna.
pub fn on_window(f: impl FnOnce() + Send + 'static) {
    let p = Box::into_raw(Box::new(Box::new(f) as Job));
    // Gdy okna już nie ma, nikt nie odbierze paczki, więc zwalniamy ją sami.
    if unsafe { PostMessageW(Some(handle()), RUN, WPARAM(0), LPARAM(p as isize)) }.is_err() { drop(unsafe { Box::from_raw(p) }); }
}

/// Obraz strony malowany bez karty graficznej. Kompozytor od razu używa swoich bitmap ponownie,
/// więc okno maluje się z własnej kopii, do której trafiają tylko zmienione fragmenty.
pub struct Screen(Mutex<Option<Copy>>);
struct Copy { dc: HDC, bitmap: HBITMAP, before: HGDIOBJ, pixels: *mut u8, size: Size }
unsafe impl Send for Copy {}
impl Copy {
    fn new(size: Size) -> Option<Self> {
        let i = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size.w, biHeight: -size.h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        unsafe {
            let mut pixels = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &i, DIB_RGB_COLORS, &mut pixels, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            Some(Self { dc, bitmap, before: SelectObject(dc, bitmap.into()), pixels: pixels.cast(), size })
        }
    }
}
impl Drop for Copy {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}
pub static SCREEN: Screen = Screen(Mutex::new(None));
impl Screen {
    pub fn update(&self, from: &Bitmap, size: Size, mut damage: Rect) {
        let size = Size { w: size.w.min(from.size.w), h: size.h.min(from.size.h) };
        if size.w <= 0 || size.h <= 0 { return; }
        {
            let mut s = self.0.lock().unwrap();
            if s.as_ref().is_none_or(|s| s.size != size) {
                *s = Copy::new(size);
                damage = Rect { x: 0, y: 0, w: size.w, h: size.h };
            }
            let Some(s) = s.as_ref() else { return };
            damage = damage.clip(size);
            if damage.w <= 0 || damage.h <= 0 { return; }
            let all = unsafe { std::slice::from_raw_parts_mut(s.pixels, size.w as usize * size.h as usize * 4) };
            for y in damage.y as usize..(damage.y + damage.h) as usize {
                let i = (y * size.w as usize + damage.x as usize) * 4;
                if !from.row(damage.x as usize, y, &mut all[i..i + damage.w as usize * 4]) { return; }
            }
        }
        let r = RECT { left: damage.x, top: damage.y, right: damage.x + damage.w, bottom: damage.y + damage.h };
        unsafe { let _ = InvalidateRect(Some(handle()), Some(&r), false); }
    }
    fn paint(&self, dc: HDC, r: &RECT) {
        if let Some(s) = self.0.lock().unwrap().as_ref() { unsafe { let _ = BitBlt(dc, r.left, r.top, r.right - r.left, r.bottom - r.top, Some(s.dc), r.left, r.top, SRCCOPY); } }
    }
    pub fn clear(&self) { *self.0.lock().unwrap() = None; }
}

pub fn create(parent: usize) -> Result<(), String> {
    let parent = HWND(parent as *mut _);
    unsafe {
        if !IsWindow(Some(parent)).as_bool() { return Err("Brak okna Majestic.".into()); }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CURSOR.store(LoadCursorW(None, IDC_ARROW).map_or(0, |c| c.0 as isize), Relaxed);
    }
    let (parent, (tx, rx)) = (parent.0 as usize, mpsc::channel());
    std::thread::spawn(move || unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: inst, lpszClassName: w!("MajesticWeb"), ..Default::default() });
        let win = CreateWindowExW(WS_EX_NOPARENTNOTIFY, w!("MajesticWeb"), w!(""), WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS, 0, 0, 1, 1, Some(HWND(parent as *mut _)), None, Some(inst), None);
        WINDOW.store(win.as_ref().map_or(0, |h| h.0 as usize), Relaxed);
        let ok = win.is_ok();
        let _ = tx.send(ok);
        if !ok { return; }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    });
    if rx.recv() == Ok(true) { Ok(()) } else { Err("Nie udało się utworzyć okna strony.".into()) }
}
pub fn show(on: bool) { on_window(move || unsafe { let _ = ShowWindow(handle(), if on { SW_SHOWNA } else { SW_HIDE }); }); }
pub fn place(x: i32, y: i32, s: Size) { on_window(move || unsafe { let _ = SetWindowPos(handle(), Some(HWND_TOP), x, y, s.w, s.h, SWP_NOACTIVATE); }); }
pub fn focus() { on_window(|| unsafe { let _ = SetFocus(Some(handle())); }); }
/// Wkłada okno z obrazem kompozytora do okna strony.
pub fn adopt(child: u64) {
    on_window(move || unsafe {
        let child = HWND(child as usize as *mut _);
        let _ = SetParent(child, Some(handle()));
        let _ = SetWindowPos(child, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOCOPYBITS);
    });
}
/// Kursor według numeru Gfx::StandardCursor.
pub fn cursor(kind: i32) {
    let id = match kind {
        3 | 21..=23 => IDC_CROSS,
        4 => IDC_IBEAM,
        5 | 9 => IDC_SIZEWE,
        6 | 10 => IDC_SIZENS,
        7 => IDC_SIZENWSE,
        8 => IDC_SIZENESW,
        11 | 13..=16 => IDC_HAND,
        12 => IDC_HELP,
        17 => IDC_SIZEALL,
        18 => IDC_WAIT,
        19 => IDC_APPSTARTING,
        20 => IDC_NO,
        _ => IDC_ARROW,
    };
    CURSOR.store(if kind == 1 { 0 } else { unsafe { LoadCursorW(None, id) }.map_or(0, |c| c.0 as isize) }, Relaxed);
    on_window(|| unsafe {
        let mut p = POINT::default();
        if GetCursorPos(&mut p).is_ok() && WindowFromPoint(p) == handle() { SetCursor(cursor_handle()); }
    });
}

pub fn clipboard() -> String {
    unsafe {
        if OpenClipboard(None).is_err() { return String::new(); }
        let mut out = String::new();
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
            let h = HGLOBAL(h.0);
            let p = GlobalLock(h) as *const u16;
            if !p.is_null() {
                let all = std::slice::from_raw_parts(p, GlobalSize(h) / 2);
                out = String::from_utf16_lossy(all.split(|c| *c == 0).next().unwrap_or(&[]));
                let _ = GlobalUnlock(h);
            }
        }
        let _ = CloseClipboard();
        out
    }
}
pub fn set_clipboard(s: &str) {
    let t: Vec<u16> = s.encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(None).is_err() { return; }
        let _ = EmptyClipboard();
        if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, t.len() * 2) {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                p.copy_from_nonoverlapping(t.as_ptr(), t.len());
                let _ = GlobalUnlock(h);
            }
            // Po udanym przekazaniu pamięć należy do systemu.
            if p.is_null() || SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(h.0))).is_err() { let _ = GlobalFree(Some(h)); }
        }
        let _ = CloseClipboard();
    }
}

fn modifiers() -> u32 {
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    let m = |on: bool, bit: u32| if on { bit } else { 0 };
    m(down(VK_CONTROL), CTRL) | m(down(VK_SHIFT), SHIFT) | m(down(VK_MENU), ALT) | m(down(VK_LWIN) || down(VK_RWIN), SUPER)
}
/// Klawisz Ladybirda dla znaku (Web::UIEvents::code_point_to_key_code).
fn key_of_char(c: u32) -> u8 {
    const SIGNS: [(&str, u8); 4] = [(")!@#$%^&*(+-/,.:", 0x60), ("\"'", 0x7c), (";<=>?[]\\_{}|~`", 0x7f), ("\n", 0x0d)];
    match char::from_u32(c).unwrap_or('\0') {
        c @ ('a'..='z' | 'A'..='Z' | '0'..='9') => c.to_ascii_uppercase() as u8,
        c @ ('\x08' | '\t' | ' ') => c as u8,
        c => SIGNS.iter().find_map(|(l, first)| l.find(c).map(|i| first + i as u8)).unwrap_or(0),
    }
}
fn char_of(vk: u16) -> u32 { unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_CHAR) & 0x7fff } }
fn key_code(vk: u16, extended: bool) -> u8 {
    match VIRTUAL_KEY(vk) {
        VK_SHIFT => 0x10,
        VK_CONTROL => if extended { 0xb1 } else { 0x11 },
        VK_MENU => if extended { 0xb2 } else { 0x12 },
        VK_INSERT => 0x7e,
        VK_LWIN => 0x92,
        VK_RWIN => 0xac,
        // Te klawisze mają w Ladybirdzie numery z Windows.
        VK_BACK | VK_TAB | VK_RETURN | VK_PAUSE | VK_CAPITAL | VK_ESCAPE | VK_SPACE | VK_PRIOR | VK_NEXT | VK_END | VK_HOME | VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN | VK_DELETE | VK_NUMLOCK | VK_SCROLL => vk as u8,
        VIRTUAL_KEY(0x30..=0x39 | 0x41..=0x5a | 0x70..=0x7b) => vk as u8,
        VIRTUAL_KEY(0x60..=0x69) => vk as u8 - 0x30,
        _ => key_of_char(char_of(vk)),
    }
}
/// Klawisz w miejscu, które na klawiaturze amerykańskiej ma ten znak.
fn physical(scan: u8) -> u8 {
    const ROWS: [(u8, &str); 4] = [(0x02, "1234567890-="), (0x10, "qwertyuiop[]"), (0x1e, "asdfghjkl;'`"), (0x2b, "\\zxcvbnm,./")];
    ROWS.iter().find_map(|(first, l)| l.as_bytes().get(scan.checked_sub(*first)? as usize)).map_or(0, |c| key_of_char(*c as u32))
}
/// Skróty przeglądarki: nie trafiają do strony, bo o nich decyduje Majestic.
fn is_browser_shortcut(k: u16, m: u32) -> bool {
    let (ctrl, shift, alt) = (m & CTRL != 0, m & SHIFT != 0, m & ALT != 0);
    let (tab, letter) = (k == VK_TAB.0, |l: &str| u8::try_from(k).is_ok_and(|k| l.as_bytes().contains(&k)));
    if k == VK_F3.0 || k == VK_F5.0 || k == VK_F11.0 { return !alt; }
    if alt && !ctrl { return k == VK_LEFT.0 || k == VK_RIGHT.0 || letter("D"); }
    if !ctrl || alt { return false; }
    tab || letter(if shift { "NTRBOG" } else { "TWLDHJRNFGM123456789" })
}
fn send_key(w: HWND, msg: u32, vk: u16, lp: isize) {
    let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let mut m = modifiers();
    let mut text = Vec::new();
    let mut c = MSG::default();
    while down && unsafe { PeekMessageW(&mut c, Some(w), WM_CHAR, WM_DEADCHAR, PM_REMOVE).as_bool() || PeekMessageW(&mut c, Some(w), WM_SYSCHAR, WM_SYSDEADCHAR, PM_REMOVE).as_bool() } {
        if c.message == WM_CHAR { text.push(c.wParam.0 as u16); }
    }
    let first = char::decode_utf16(text.iter().copied()).next().map(|c| c.map_or_else(|e| e.unpaired_surrogate() as u32, |c| c as u32));
    let typed = first.filter(|c| (*c >= 32 || *c == 13 || *c == 9) && *c != 127);
    // AltGr to Ctrl+Alt: znak z niego jest zwykłym tekstem, nie skrótem.
    if typed.is_some() && m & (CTRL | ALT) == CTRL | ALT { m &= !(CTRL | ALT); }
    if down && is_browser_shortcut(vk, m) {
        emit(serde_json::json!({"e": "key", "vk": vk, "ctrl": m & CTRL != 0, "shift": m & SHIFT != 0, "alt": m & ALT != 0}));
        return;
    }
    call(Call::Key(KeyEvent {
        kind: !down as u8, key: key_code(vk, lp & 1 << 24 != 0), modifiers: m,
        code_point: typed.map_or(0, |c| if c == 13 { 10 } else { c }), repeat: down && lp & 1 << 30 != 0, insert_text: typed.is_some() && m & CTRL == 0,
        scrolled: false, nothing_to_scroll: None, id: 0, commands: vec![], native_binding: false,
        physical_key: physical((lp >> 16) as u8), unmodified_key: key_of_char(char_of(vk)),
    }));
}

/// Pamięć o ostatnim kliknięciu, z której wynika podwójne i potrójne.
struct Clicks { tracking: bool, count: i32, time: u32, at: (i32, i32), button: u8 }
thread_local! { static CLICKS: RefCell<Clicks> = const { RefCell::new(Clicks { tracking: false, count: 0, time: 0, at: (0, 0), button: 0 }) }; }

fn send_mouse(kind: u8, p: (i32, i32), button: u8, wp: usize, clicks: i32, (dx, dy): (f64, f64)) {
    let mut s = POINT { x: p.0, y: p.1 };
    unsafe { let _ = ClientToScreen(handle(), &mut s); }
    let buttons = [(MK_LBUTTON, PRIMARY), (MK_RBUTTON, SECONDARY), (MK_MBUTTON, MIDDLE), (MK_XBUTTON1, BACK), (MK_XBUTTON2, FORWARD)].iter().filter(|(k, _)| wp & k.0 as usize != 0).map(|b| b.1).sum();
    // Jeden ząbek kółka to 120 jednostek i trzy wiersze po 40 pikseli.
    call(Call::Mouse(MouseEvent { kind, position: Point { x: p.0, y: p.1 }, screen: Point { x: s.x, y: s.y }, button, buttons, modifiers: modifiers(), dx, dy, ticks_x: dx, ticks_y: dy, clicks, ..Default::default() }));
}
fn press(w: HWND, p: (i32, i32), b: u8, wp: usize) {
    let n = CLICKS.with_borrow_mut(|c| unsafe {
        let now = GetMessageTime() as u32;
        let near = (p.0 - c.at.0).abs() <= GetSystemMetrics(SM_CXDOUBLECLK) && (p.1 - c.at.1).abs() <= GetSystemMetrics(SM_CYDOUBLECLK);
        c.count = if b == c.button && near && now.wrapping_sub(c.time) <= GetDoubleClickTime() { c.count + 1 } else { 1 };
        (c.time, c.at, c.button) = (now, p, b);
        c.count
    });
    unsafe {
        let _ = SetFocus(Some(w));
        SetCapture(w);
    }
    send_mouse(MOUSE_DOWN, p, b, wp, n, (0.0, 0.0));
}
fn release(p: (i32, i32), b: u8, wp: usize) {
    if wp & (MK_LBUTTON | MK_RBUTTON | MK_MBUTTON | MK_XBUTTON1 | MK_XBUTTON2).0 as usize == 0 { unsafe { let _ = ReleaseCapture(); } }
    send_mouse(MOUSE_UP, p, b, wp, CLICKS.with_borrow(|c| c.count), (0.0, 0.0));
}

extern "system" fn window_proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    let high = (wp.0 >> 16) as i16;
    let extra = if high == 1 { BACK } else { FORWARD };
    match msg {
        RUN => { let f = unsafe { Box::from_raw(lp.0 as *mut Job) }; f(); }
        WM_MOUSEMOVE => {
            if !CLICKS.with_borrow(|c| c.tracking) {
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: w, dwHoverTime: 0 };
                let on = unsafe { TrackMouseEvent(&mut t) }.is_ok();
                CLICKS.with_borrow_mut(|c| c.tracking = on);
            }
            send_mouse(MOUSE_MOVE, p, 0, wp.0, 0, (0.0, 0.0));
        }
        WM_MOUSELEAVE => {
            CLICKS.with_borrow_mut(|c| c.tracking = false);
            send_mouse(MOUSE_LEAVE, (-1, -1), 0, 0, 0, (0.0, 0.0));
        }
        WM_LBUTTONDOWN => press(w, p, PRIMARY, wp.0),
        WM_RBUTTONDOWN => press(w, p, SECONDARY, wp.0),
        WM_MBUTTONDOWN => press(w, p, MIDDLE, wp.0),
        WM_XBUTTONDOWN => { press(w, p, extra, wp.0); return LRESULT(1); }
        WM_LBUTTONUP => release(p, PRIMARY, wp.0),
        WM_RBUTTONUP => release(p, SECONDARY, wp.0),
        WM_MBUTTONUP => release(p, MIDDLE, wp.0),
        WM_XBUTTONUP => { release(p, extra, wp.0); return LRESULT(1); }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let mut s = POINT { x: p.0, y: p.1 };
            unsafe { let _ = ScreenToClient(w, &mut s); }
            let d = if msg == WM_MOUSEWHEEL { -(high as f64) } else { high as f64 };
            let sideways = msg == WM_MOUSEHWHEEL || wp.0 & MK_SHIFT.0 as usize != 0;
            send_mouse(MOUSE_WHEEL, (s.x, s.y), 0, wp.0 & 0xffff, 0, if sideways { (d, 0.0) } else { (0.0, d) });
        }
        WM_KEYDOWN | WM_KEYUP => send_key(w, msg, wp.0 as u16, lp.0),
        WM_SYSKEYDOWN | WM_SYSKEYUP => {
            send_key(w, msg, wp.0 as u16, lp.0);
            if wp.0 as u16 == VK_F4.0 { return unsafe { DefWindowProcW(w, msg, wp, lp) }; }
        }
        WM_SETFOCUS | WM_KILLFOCUS => call(Call::Focus(msg == WM_SETFOCUS)),
        WM_SETCURSOR if lp.0 as u16 as u32 == HTCLIENT => { unsafe { SetCursor(cursor_handle()); } return LRESULT(1); }
        WM_MOUSEACTIVATE => return LRESULT(MA_ACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => unsafe {
            let mut s = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut s);
            SCREEN.paint(dc, &s.rcPaint);
            let _ = EndPaint(w, &s);
        },
        // Okno Majestic zniknęło, więc silnik nie ma już dla kogo działać.
        WM_DESTROY => { call(Call::Quit); unsafe { PostQuitMessage(0); } }
        _ => return unsafe { DefWindowProcW(w, msg, wp, lp) },
    }
    LRESULT(0)
}
/// Tekst dla funkcji Windows. Musi żyć dłużej niż wskaźnik.
pub struct Wide(Vec<u16>);
impl Wide {
    pub fn new(s: &str) -> Self { Self(s.encode_utf16().filter(|c| *c != 0).chain([0]).collect()) }
    pub fn ptr(&self) -> PCWSTR { PCWSTR(self.0.as_ptr()) }
    pub fn units(&mut self) -> &mut [u16] { &mut self.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_match_ladybird() {
        for (c, k) in [('a', 0x41), ('Z', 0x5a), ('5', 0x35), (')', 0x60), ('(', 0x69), ('+', PLUS), ('-', MINUS), (':', 0x6f), ('"', 0x7c), ('\'', 0x7d), (';', 0x7f), ('=', EQUAL), ('[', 0x84), ('\\', 0x86), ('`', 0x8c), ('\n', 0x0d), ('ą', 0)] {
            assert_eq!(key_of_char(c as u32), k, "{c:?}");
        }
        for (s, c) in [(0x02, '1'), (0x0b, '0'), (0x0d, '='), (0x1b, ']'), (0x1e, 'a'), (0x29, '`'), (0x2b, '\\'), (0x2c, 'z'), (0x35, '/')] { assert_eq!(physical(s), key_of_char(c as u32)); }
        assert_eq!((physical(0x0e), physical(0x1d), physical(0x2a), physical(0x36), physical(0)), (0, 0, 0, 0, 0));
        assert_eq!((key_code(0x65, false), key_code(0x11, true), key_code(0x74, false)), (b'5', 0xb1, 0x74));
    }
    #[test]
    fn browser_shortcuts() {
        for (k, m) in [(b'T', CTRL), (b'9', CTRL), (9, CTRL | SHIFT), (b'O', CTRL | SHIFT), (0x74, 0), (0x25, ALT), (b'D', ALT), (b'F', CTRL), (0x72, SHIFT)] { assert!(is_browser_shortcut(k as u16, m), "{k}"); }
        for (k, m) in [(b'C', CTRL), (b'T', 0), (b'T', CTRL | ALT), (b'0', CTRL), (0x74, ALT), (b'W', CTRL | SHIFT)] { assert!(!is_browser_shortcut(k as u16, m), "{k}"); }
    }
}
