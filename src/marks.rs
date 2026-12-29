//! Zakładki: import z Edge i z pliku HTML oraz ikony stron na pasku.
use crate::store::{self, Bookmark};
use serde_json::Value;
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}};

fn usable(u: &str) -> bool { ["http://", "https://", "file://"].iter().any(|p| u.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p))) }

/// Edge trzyma ulubione w zwykłym pliku JSON, osobno dla każdego profilu.
pub fn from_edge() -> Result<Vec<Bookmark>, String> {
    let d = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Microsoft\\Edge\\User Data");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&d).map_err(|_| "Nie widzę ulubionych Edge na tym komputerze.")?.flatten().map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| { let n = n.to_string_lossy(); n == "Default" || n.starts_with("Profile ") })).map(|p| p.join("Bookmarks")).filter(|p| p.is_file()).collect();
    files.sort();
    let mut v = vec![];
    for f in &files {
        let t = std::fs::read(f).map_err(|_| "Nie można odczytać ulubionych Edge.")?;
        v.extend(edge_json(&t).ok_or("Plik ulubionych Edge ma nieznany format.")?);
    }
    for f in &files { edge_icons(&f.with_file_name("Favicons"), &v); }
    if v.is_empty() { Err("Edge nie ma żadnych ulubionych.".into()) } else { Ok(v) }
}
/// SQLite wbudowany w Windows.
mod sql {
    use std::ffi::{c_char, c_int, c_void};
    #[link(name = "winsqlite3", kind = "raw-dylib")]
    unsafe extern "system" {
        pub fn sqlite3_open_v2(f: *const c_char, db: *mut *mut c_void, flags: c_int, vfs: *const c_char) -> c_int;
        pub fn sqlite3_prepare_v2(db: *mut c_void, q: *const c_char, n: c_int, s: *mut *mut c_void, tail: *mut *const c_char) -> c_int;
        pub fn sqlite3_step(s: *mut c_void) -> c_int;
        pub fn sqlite3_column_blob(s: *mut c_void, i: c_int) -> *const u8;
        pub fn sqlite3_column_bytes(s: *mut c_void, i: c_int) -> c_int;
        pub fn sqlite3_finalize(s: *mut c_void) -> c_int;
        pub fn sqlite3_close(db: *mut c_void) -> c_int;
    }
}
/// Ikony stron z ulubionych. Czyta kopię bazy, bo oryginał trzyma otwarty Edge. Brak ikon nie przerywa importu.
fn edge_icons(db: &Path, marks: &[Bookmark]) {
    let tmp = store::dir().join("ikony-edge.tmp");
    let _ = std::fs::create_dir_all(store::dir().join("ikony"));
    if std::fs::copy(db, &tmp).is_err() { return; }
    let want: HashSet<String> = marks.iter().filter_map(|b| crate::app::host(&b.url)).collect();
    let mut best: HashMap<String, Vec<u8>> = HashMap::new();
    // Od najmniejszych, więc zostaje największa ikona do 32 pikseli.
    let q = c"SELECT m.page_url, b.image_data FROM icon_mapping m JOIN favicon_bitmaps b ON b.icon_id = m.icon_id WHERE b.width BETWEEN 16 AND 32 ORDER BY b.width";
    if let Ok(f) = std::ffi::CString::new(tmp.to_string_lossy().as_bytes()) {
        // SAFETY: wskaźniki z kolumn są ważne do następnego kroku, a dane kopiujemy od razu.
        unsafe {
            let (mut d, mut s) = (std::ptr::null_mut(), std::ptr::null_mut());
            if sql::sqlite3_open_v2(f.as_ptr(), &mut d, 1, std::ptr::null()) == 0 && sql::sqlite3_prepare_v2(d, q.as_ptr(), -1, &mut s, std::ptr::null_mut()) == 0 {
                let col = |i| { let p = sql::sqlite3_column_blob(s, i); if p.is_null() { &[][..] } else { std::slice::from_raw_parts(p, sql::sqlite3_column_bytes(s, i) as usize) } };
                while sql::sqlite3_step(s) == 100 {
                    if let Some(h) = std::str::from_utf8(col(0)).ok().and_then(crate::app::host).filter(|h| want.contains(h)) && col(1).starts_with(b"\x89PNG") { best.insert(h, col(1).to_vec()); }
                }
            }
            sql::sqlite3_finalize(s);
            sql::sqlite3_close(d);
        }
    }
    let _ = std::fs::remove_file(&tmp);
    for (h, b) in best { if let Some(p) = icon_path(&h) { let _ = store::write(&p.with_file_name(format!("{h}.png")), &b); } }
}
fn edge_json(b: &[u8]) -> Option<Vec<Bookmark>> {
    let j: Value = serde_json::from_slice(b).ok()?;
    let r = j.get("roots")?;
    let mut v = vec![];
    for (k, folder) in [("bookmark_bar", ""), ("other", "Inne ulubione"), ("synced", "Ulubione z telefonu")] {
        if let Some(n) = r.get(k) { edge_node(n, folder, &mut v); }
    }
    Some(v)
}
fn edge_node(n: &Value, folder: &str, v: &mut Vec<Bookmark>) {
    for c in n.get("children").and_then(Value::as_array).into_iter().flatten() {
        let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
        if s("type") == "folder" { edge_node(c, &inside(folder, &s("name")), v); }
        else if usable(&s("url")) { v.push(Bookmark { title: s("name"), url: s("url"), folder: folder.into() }); }
    }
}
fn inside(folder: &str, name: &str) -> String { if folder.is_empty() { name.into() } else { format!("{folder} / {name}") } }

/// Plik HTML, który eksportuje każda przeglądarka.
pub fn from_html(t: &str) -> Vec<Bookmark> {
    let (mut v, mut path, mut next): (_, Vec<String>, _) = (vec![], vec![], None::<String>);
    let mut rest = t;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let Some(e) = rest.find('>') else { break };
        let (tag, after) = (&rest[..e], &rest[e + 1..]);
        let name = tag.split(char::is_whitespace).next().unwrap_or("").to_ascii_lowercase();
        let text = plain(after.split('<').next().unwrap_or("").trim());
        match name.as_str() {
            // Folder oznaczony jako pasek zakładek ląduje wprost na pasku.
            "h3" => next = Some(if attr(tag, "personal_toolbar_folder").is_some_and(|x| x.eq_ignore_ascii_case("true")) { String::new() } else { text }),
            "dl" => path.push(next.take().unwrap_or_default()),
            "/dl" => { path.pop(); }
            "a" => if let Some(u) = attr(tag, "href").map(|u| plain(&u)).filter(|u| usable(u)) {
                v.push(Bookmark { title: text, url: u, folder: path.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" / ") });
            },
            _ => {}
        }
        rest = after;
    }
    v
}
fn attr(tag: &str, name: &str) -> Option<String> {
    let i = tag.to_ascii_lowercase().find(&format!(" {name}=\""))? + name.len() + 3;
    Some(tag[i..].split('"').next()?.to_string())
}
fn plain(s: &str) -> String { s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&") }

/// Dodaje nowe zakładki, pomija adresy, które już są. Nietknięty zestaw startowy ustępuje importowi.
pub fn merge(have: &mut Vec<Bookmark>, new: Vec<Bookmark>) -> (usize, usize) {
    if *have == store::default_bookmarks() && !new.is_empty() { have.clear(); }
    let mut seen: HashSet<String> = have.iter().map(|b| b.url.clone()).collect();
    let all = new.len();
    let before = have.len();
    have.extend(new.into_iter().filter(|b| seen.insert(b.url.clone())));
    (have.len() - before, all - (have.len() - before))
}

fn icon_path(host: &str) -> Option<PathBuf> {
    let ok = !host.is_empty() && host.len() < 120 && !host.contains("..") && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    ok.then(|| store::dir().join("ikony").join(format!("{host}.rgba")))
}
pub fn save_icon(host: &str, w: u32, h: u32, px: &[u8]) {
    let Some(p) = icon_path(host) else { return };
    let b: Vec<u8> = w.to_le_bytes().into_iter().chain(h.to_le_bytes()).chain(px.iter().copied()).collect();
    if std::fs::read(&p).ok().as_ref() != Some(&b) { let _ = store::write(&p, &b); }
}
pub fn load_icon(host: &str) -> Option<slint::Image> {
    let p = icon_path(host)?;
    let Ok(b) = std::fs::read(&p) else { return slint::Image::load_from_path(&p.with_file_name(format!("{host}.png"))).ok() };
    let n = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let (w, h) = (n(0)?, n(4)?);
    if w == 0 || w > 256 || h > 256 || b.len() != 8 + (w * h * 4) as usize { return None; }
    Some(slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&b[8..], w, h)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edge() {
        let j = r#"{"roots":{"bookmark_bar":{"type":"folder","children":[{"type":"url","name":"A","url":"https://a.pl/"},{"type":"folder","name":"Praca","children":[{"type":"url","name":"B","url":"https://b.pl/"},{"type":"url","name":"x","url":"javascript:alert(1)"}]}]},"other":{"type":"folder","children":[{"type":"folder","name":"C","children":[{"type":"url","name":"","url":"https://c.pl/"}]}]}}}"#;
        let v = edge_json(j.as_bytes()).unwrap();
        assert_eq!(v.iter().map(|b| (b.title.as_str(), b.folder.as_str())).collect::<Vec<_>>(), [("A", ""), ("B", "Praca"), ("", "Inne ulubione / C")]);
        assert!(edge_json(b"{}").is_none());
    }
    #[test]
    fn html() {
        let t = "<TITLE>Bookmarks</TITLE><DL><p>\n<DT><H3 ADD_DATE=\"1\" PERSONAL_TOOLBAR_FOLDER=\"true\">Pasek</H3>\n<DL><p><DT><A HREF=\"https://a.pl/?x=1&amp;y=2\" ICON=\"data:\">A &amp; B</A>\n<DT><H3>Żółte</H3><DL><p><DT><A HREF=\"https://b.pl/\">B</A></DL><p></DL><p><DT><A HREF=\"https://c.pl/\">C</A></DL>";
        let v = from_html(t);
        assert_eq!(v.iter().map(|b| (b.title.as_str(), b.url.as_str(), b.folder.as_str())).collect::<Vec<_>>(), [("A & B", "https://a.pl/?x=1&y=2", ""), ("B", "https://b.pl/", "Żółte"), ("C", "https://c.pl/", "")]);
    }
    #[test]
    fn merging() {
        let b = |u: &str| Bookmark { title: "t".into(), url: u.into(), folder: String::new() };
        let mut h = store::default_bookmarks();
        assert_eq!(merge(&mut h, vec![b("https://a/"), b("https://a/"), b("https://b/")]), (2, 1));
        assert_eq!(h.len(), 2);
        assert_eq!(merge(&mut h, vec![b("https://b/"), b("https://c/")]), (1, 1));
        assert!(icon_path("../x").is_none() && icon_path("a.pl").is_some());
    }
}
