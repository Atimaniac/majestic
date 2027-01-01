//! Pytania strony do użytkownika: komunikaty, pola tekstowe, wybór pliku, listy i menu. Odpowiedź trafia do silnika.
use crate::{Call, call, engine::Engine, types::*, window::{self, Wide, on_window}};
use std::{path::PathBuf, sync::atomic::{AtomicI32, Ordering::Relaxed}};
use windows::{Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW, UI::{Controls::{Dialogs::*, EM_SETSEL}, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*}}, core::{PCWSTR, PWSTR, w}};

pub enum Kind { Ok, Yes, No }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Choice { Back, Forward, Reload, OpenLink, CopyLink, OpenImage, SaveImage, Undo, Cut, Copy, Paste, All }

fn root() -> HWND { unsafe { GetAncestor(window::handle(), GA_ROOT) } }
fn back(f: impl FnOnce(&Engine) + Send + 'static) { call(Call::Do(Box::new(move |e| f(e)))); }
fn message(t: &str, k: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT { let t = Wide::new(t); unsafe { MessageBoxW(Some(root()), t.ptr(), w!("Majestic"), k) } }

pub fn alert(t: String, f: impl FnOnce(&Engine) + Send + 'static) { on_window(move || { message(&t, MB_OK); back(f); }); }
pub fn confirm(t: String, k: Kind, f: impl FnOnce(&Engine, bool) + Send + 'static) {
    on_window(move || {
        let r = message(&t, MB_ICONQUESTION | match k { Kind::Ok => MB_OKCANCEL, Kind::Yes => MB_YESNO, Kind::No => MB_YESNO | MB_DEFBUTTON2 });
        back(move |e| f(e, r == IDOK || r == IDYES));
    });
}
/// Okno z polami tekstowymi: nazwa, wartość, czy ukryć. Brak wyniku oznacza anulowanie.
pub fn ask(t: String, fields: Vec<(&'static str, String, bool)>, f: impl FnOnce(&Engine, Option<Vec<String>>) + Send + 'static) {
    on_window(move || { let r = unsafe { form(&t, &fields) }; back(move |e| f(e, r)); });
}

const BACK: COLORREF = COLORREF(0x22140f);
const FIELD: COLORREF = COLORREF(0x32221c);
const TEXT: COLORREF = COLORREF(0xf4ece8);
static RESULT: AtomicI32 = AtomicI32::new(0);
extern "system" fn form_proc(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_COMMAND if [IDOK.0, IDCANCEL.0].contains(&(wp.0 as u16 as i32)) => RESULT.store(wp.0 as u16 as i32, Relaxed),
        WM_CLOSE => RESULT.store(IDCANCEL.0, Relaxed),
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => unsafe {
            let (dc, c) = (HDC(wp.0 as *mut _), if m == WM_CTLCOLOREDIT { FIELD } else { BACK });
            SetTextColor(dc, TEXT);
            SetBkColor(dc, c);
            // Pędzel systemowy, więc nie trzeba go zwalniać.
            SetDCBrushColor(dc, c);
            return LRESULT(GetStockObject(DC_BRUSH).0 as isize);
        },
        WM_ERASEBKGND => unsafe {
            let (dc, mut r) = (HDC(wp.0 as *mut _), RECT::default());
            let _ = GetClientRect(w, &mut r);
            SetDCBrushColor(dc, BACK);
            FillRect(dc, &r, HBRUSH(GetStockObject(DC_BRUSH).0));
            return LRESULT(1);
        },
        _ => return unsafe { DefWindowProcW(w, m, wp, lp) },
    }
    LRESULT(0)
}
unsafe fn form(text: &str, fields: &[(&str, String, bool)]) -> Option<Vec<String>> {
    unsafe {
        let (root, inst) = (root(), HINSTANCE::from(GetModuleHandleW(None).ok()?));
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(form_proc), hInstance: inst, lpszClassName: w!("MajesticAsk"), hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() });
        let dpi = GetDpiForWindow(root).max(96);
        let px = |v: i32| v * dpi as i32 / 96;
        let font = CreateFontW(-px(14), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
        let mut t = Wide::new(text);
        let mut area = RECT { right: px(380), ..Default::default() };
        let dc = GetDC(Some(root));
        let old = SelectObject(dc, font.into());
        // Bez końcowego zera, bo długość podajemy.
        let n = t.units().len() - 1;
        DrawTextW(dc, &mut t.units()[..n], &mut area, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        SelectObject(dc, old);
        ReleaseDC(Some(root), dc);
        let head = area.bottom.min(px(300));
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
        let mut r = RECT { left: 0, top: 0, right: px(420), bottom: px(84) + head + px(56) * fields.len() as i32 };
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, WS_EX_DLGMODALFRAME, dpi);
        let mut o = RECT::default();
        let _ = GetWindowRect(root, &mut o);
        let (cw, ch) = (r.right - r.left, r.bottom - r.top);
        let Ok(win) = CreateWindowExW(WS_EX_DLGMODALFRAME, w!("MajesticAsk"), w!("Majestic"), style, (o.left + o.right - cw) / 2, (o.top + o.bottom - ch) / 3, cw, ch, Some(root), None, Some(inst), None) else { let _ = DeleteObject(font.into()); return None };
        let add = |class: PCWSTR, text: PCWSTR, st: u32, x: i32, y: i32, (w, h): (i32, i32), id: i32| {
            let e = CreateWindowExW(WINDOW_EX_STYLE(0), class, text, WS_CHILD | WS_VISIBLE | WINDOW_STYLE(st), x, y, w, h, Some(win), Some(HMENU(id as isize as *mut _)), Some(inst), None).unwrap_or_default();
            SendMessageW(e, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            e
        };
        const NOPREFIX: u32 = 0x80; // SS_NOPREFIX
        let mut y = px(20);
        add(w!("STATIC"), t.ptr(), NOPREFIX, px(20), y, (px(380), head), -1);
        y += head + px(12);
        let mut edits = vec![];
        for (i, (label, value, secret)) in fields.iter().enumerate() {
            add(w!("STATIC"), Wide::new(label).ptr(), NOPREFIX, px(20), y, (px(380), px(20)), -1);
            edits.push(add(w!("EDIT"), Wide::new(value).ptr(), WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32 | if *secret { ES_PASSWORD as u32 } else { 0 }, px(20), y + px(20), (px(380), px(26)), 100 + i as i32));
            y += px(56);
        }
        add(w!("BUTTON"), w!("OK"), WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32, px(200), y + px(4), (px(95), px(30)), IDOK.0);
        add(w!("BUTTON"), w!("Anuluj"), WS_TABSTOP.0, px(305), y + px(4), (px(95), px(30)), IDCANCEL.0);
        RESULT.store(0, Relaxed);
        let _ = EnableWindow(root, false);
        let _ = ShowWindow(win, SW_SHOW);
        let _ = SetFocus(Some(edits[0]));
        SendMessageW(edits[0], EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        let mut m = MSG::default();
        while RESULT.load(Relaxed) == 0 && IsWindow(Some(root)).as_bool() && GetMessageW(&mut m, None, 0, 0).0 > 0 {
            if !IsDialogMessageW(win, &m).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        let out = (RESULT.load(Relaxed) == IDOK.0).then(|| edits.iter().map(|e| {
            let mut b = vec![0u16; GetWindowTextLengthW(*e) as usize + 1];
            let n = GetWindowTextW(*e, &mut b);
            String::from_utf16_lossy(&b[..n as usize])
        }).collect());
        let _ = EnableWindow(root, true);
        let _ = DestroyWindow(win);
        let _ = DeleteObject(font.into());
        let _ = SetForegroundWindow(root);
        out
    }
}

pub fn pick_file(f: impl FnOnce(&Engine, Option<PathBuf>) + Send + 'static) {
    use std::os::windows::ffi::OsStringExt;
    on_window(move || {
        let mut path = [0u16; 4096];
        let mut o = OPENFILENAMEW { lStructSize: size_of::<OPENFILENAMEW>() as u32, hwndOwner: root(), lpstrFile: PWSTR(path.as_mut_ptr()), nMaxFile: path.len() as u32, Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER, ..Default::default() };
        let ok = unsafe { GetOpenFileNameW(&mut o) }.as_bool();
        let p = ok.then(|| std::ffi::OsString::from_wide(path.split(|c| *c == 0).next().unwrap_or(&[])).into());
        back(move |e| f(e, p));
    });
}
/// Pokazuje menu w punkcie okna strony i zwraca numer wiersza. Pusty tekst to kreska.
fn popup(rows: &[(String, MENU_ITEM_FLAGS)], x: i32, y: i32, extra: TRACK_POPUP_MENU_FLAGS) -> Option<usize> {
    unsafe {
        let m = CreatePopupMenu().ok()?;
        for (i, (t, k)) in rows.iter().enumerate() { let _ = AppendMenuW(m, if t.is_empty() { MF_SEPARATOR } else { *k }, i + 1, Wide::new(t).ptr()); }
        let mut p = POINT { x, y };
        let _ = ClientToScreen(window::handle(), &mut p);
        let n = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | extra, p.x, p.y, None, window::handle(), None).0;
        let _ = DestroyMenu(m);
        usize::try_from(n - 1).ok()
    }
}
pub fn select(at: Rect, items: Vec<Select>, f: impl FnOnce(&Engine, Option<u32>) + Send + 'static) {
    let (mut rows, mut ids) = (vec![], vec![]);
    let mut add = |text: String, flags, id| { rows.push((text, flags)); ids.push(id); };
    // Znak & w menu podkreśla następną literę, a pusty tekst jest kreską.
    let label = |i: &str| if i.is_empty() { " ".to_string() } else { i.replace('&', "&&") };
    let flags = |i: &Item| MF_STRING | if i.disabled { MF_GRAYED } else { MF_STRING } | if i.selected { MF_CHECKED } else { MF_STRING };
    for i in items {
        match i {
            Select::One(i) => add(label(&i.label.to_string_lossy()), flags(&i), i.id),
            Select::Group(name, l) => {
                add(label(&name.to_string_lossy()), MF_GRAYED, 0);
                for i in l { add("    ".to_string() + &label(&i.label.to_string_lossy()), flags(&i), i.id); }
            }
            Select::Line | Select::Hint => add(String::new(), MF_SEPARATOR, 0),
        }
    }
    on_window(move || {
        let id = popup(&rows, at.x, at.y + at.h, TRACK_POPUP_MENU_FLAGS(0)).and_then(|i| ids.get(i).copied());
        back(move |e| f(e, id));
    });
}
fn rows(m: &Menu) -> Vec<Option<(Choice, &'static str)>> {
    use Choice::*;
    let mut l = vec![];
    if m.link.is_some() { l.extend([Some((OpenLink, "Otwórz w nowej karcie")), Some((CopyLink, "Kopiuj adres linku")), None]); }
    if m.image.is_some() { l.extend([Some((OpenImage, "Otwórz obraz w nowej karcie")), Some((SaveImage, "Zapisz obraz")), None]); }
    if m.editable { l.extend([(Undo, "Cofnij"), (Cut, "Wytnij"), (Copy, "Kopiuj"), (Paste, "Wklej")].map(Some)); }
    else if m.selected { l.push(Some((Copy, "Kopiuj"))); }
    else { l.extend([(Back, "Wstecz"), (Forward, "Dalej"), (Reload, "Odśwież")].map(Some)); }
    l.push(Some((All, "Zaznacz wszystko")));
    l
}
/// Menu pod prawym przyciskiem.
pub fn page_menu(m: Menu, f: impl FnOnce(&Engine, Choice, Menu) + Send + 'static) {
    on_window(move || {
        let l = rows(&m);
        let texts: Vec<_> = l.iter().map(|r| (r.map_or("", |r| r.1).to_string(), MF_STRING)).collect();
        if let Some(c) = popup(&texts, m.at.x, m.at.y, TPM_RIGHTBUTTON).and_then(|i| l.get(i).copied().flatten()) { back(move |e| f(e, c.0, m)); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_depends_on_what_is_under_the_mouse() {
        let of = |editable, selected, link: Option<&str>, image: Option<&str>| rows(&Menu { id: 0, at: Point::default(), editable, selected, link: link.map(Into::into), image: image.map(Into::into) }).into_iter().map(|r| r.map(|r| r.0)).collect::<Vec<_>>();
        use Choice::*;
        assert_eq!(of(false, false, None, None), [Some(Back), Some(Forward), Some(Reload), Some(All)]);
        assert_eq!(of(false, true, None, None), [Some(Copy), Some(All)]);
        assert_eq!(of(true, true, Some("a"), Some("b")), [Some(OpenLink), Some(CopyLink), None, Some(OpenImage), Some(SaveImage), None, Some(Undo), Some(Cut), Some(Copy), Some(Paste), Some(All)]);
    }
}
