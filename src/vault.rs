//! Sejf haseł: plik szyfrowany kluczem konta Windows (DPAPI) i import z pliku CSV wyeksportowanego w Edge.
use serde::{Deserialize, Serialize};
use windows::{Win32::{Foundation::{HLOCAL, LocalFree}, Security::Cryptography::*}, core::PCWSTR};
use zeroize::Zeroize;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Login { pub origin: String, pub user: String, pub pass: String }
impl Drop for Login { fn drop(&mut self) { self.pass.zeroize(); } }

pub fn seal(data: &[u8]) -> Option<Vec<u8>> { dpapi(data, true) }
pub fn open(data: &[u8]) -> Option<Vec<u8>> { dpapi(data, false) }
fn dpapi(data: &[u8], enc: bool) -> Option<Vec<u8>> {
    let i = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut o = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if enc { CryptProtectData(&i, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut o).ok()?; }
        else { CryptUnprotectData(&i, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut o).ok()?; }
        let s = std::slice::from_raw_parts_mut(o.pbData, o.cbData as usize);
        let v = s.to_vec();
        s.zeroize();
        let _ = LocalFree(Some(HLOCAL(o.pbData as *mut _)));
        Some(v)
    }
}

/// Zaszyfrowany plik tego konta Windows. Gdy plik należy do innego konta (przeniesiona wersja portable),
/// zostaje nietknięty, a to konto dostaje własny obok.
pub fn file(name: &str) -> std::path::PathBuf { own(crate::store::dir(), name, &std::env::var("COMPUTERNAME").unwrap_or_default()) }
fn own(d: &std::path::Path, name: &str, pc: &str) -> std::path::PathBuf {
    let p = d.join(format!("{name}.bin"));
    match std::fs::read(&p) { Ok(b) if open(&b).is_none() => d.join(format!("{name}-{pc}.bin")), _ => p }
}

pub struct Vault { pub items: Vec<Login>, pub locked: bool }
impl Vault {
    pub fn load() -> Self {
        let p = file("sejf");
        let Ok(b) = std::fs::read(p) else { return Self { items: vec![], locked: false } };
        match open(&b).and_then(|mut d| { let r = serde_json::from_slice(&d).ok(); d.zeroize(); r }) {
            Some(items) => Self { items, locked: false },
            // Pliku nie da się odczytać: nie wolno go nadpisać.
            None => Self { items: vec![], locked: true },
        }
    }
    pub fn save(&self) -> bool {
        if self.locked { return false; }
        let Ok(mut j) = serde_json::to_vec(&self.items) else { return false };
        let s = seal(&j);
        j.zeroize();
        s.is_some_and(|b| crate::store::write(&file("sejf"), &b).is_ok())
    }
    /// Zwraca (dodane, zmienione).
    pub fn merge(&mut self, new: Vec<Login>) -> (usize, usize) {
        let (mut a, mut c) = (0, 0);
        for n in new {
            match self.items.iter_mut().find(|l| l.origin == n.origin && l.user == n.user) {
                Some(l) if l.pass != n.pass => { l.pass = n.pass.clone(); c += 1; }
                Some(_) => {}
                None => { self.items.push(n); a += 1; }
            }
        }
        self.items.sort_by(|x, y| (&x.origin, &x.user).cmp(&(&y.origin, &y.user)));
        (a, c)
    }
    /// Tylko dokładnie ten sam adres (schemat, host, port), żeby podrobiona strona nic nie dostała.
    pub fn for_origin(&self, o: &str) -> Vec<&Login> { if o.is_empty() { vec![] } else { self.items.iter().filter(|l| l.origin == o).collect() } }
}

pub fn origin(u: &str) -> Option<String> {
    let u = url::Url::parse(u).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.origin().ascii_serialization())
}

fn csv(t: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell, mut q) = (vec![], vec![], String::new(), false);
    let mut it = t.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' if q => if it.peek() == Some(&'"') { it.next(); cell.push('"') } else { q = false },
            '"' if cell.is_empty() => q = true,
            ',' if !q => row.push(std::mem::take(&mut cell)),
            '\r' if !q => {}
            '\n' if !q => { row.push(std::mem::take(&mut cell)); rows.push(std::mem::take(&mut row)); }
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() { row.push(cell); rows.push(row); }
    rows
}

/// Zwraca hasła i liczbę pominiętych wierszy. Kolumny rozpoznaje po nazwach.
pub fn parse_csv(t: &str) -> Result<(Vec<Login>, usize), &'static str> {
    let rows = csv(t);
    let h: Vec<String> = rows.first().ok_or("Plik jest pusty.")?.iter().map(|s| s.trim().to_lowercase()).collect();
    let col = |n: &str| h.iter().position(|x| x == n);
    let (Some(u), Some(l), Some(p)) = (col("url"), col("username"), col("password")) else { return Err("To nie jest plik haseł z Edge (brak kolumn url, username, password).") };
    let (mut v, mut skip) = (vec![], 0);
    for r in &rows[1..] {
        match (r.get(u).and_then(|x| origin(x)), r.get(l), r.get(p)) {
            (Some(origin), Some(user), Some(pass)) if !pass.is_empty() => v.push(Login { origin, user: user.clone(), pass: pass.clone() }),
            _ => skip += 1,
        }
    }
    Ok((v, skip))
}

/// Skrypt wypełniający formularz. Adres sprawdza jeszcze raz sama strona, bo mogła się zmienić.
pub fn fill_script(l: &Login) -> String {
    let j = |s: &str| serde_json::to_string(s).unwrap_or_default();
    format!("(()=>{{if(location.origin!=={o})return 0;const vis=e=>e.offsetParent!==null&&!e.disabled&&!e.readOnly;const all=[...document.querySelectorAll('input')].filter(vis);
const p=all.find(e=>e.type==='password');const isU=e=>['text','email','tel',''].includes(e.type);
const u=p?all.slice(0,all.indexOf(p)).reverse().find(isU):all.find(e=>/user|login|email/i.test(e.autocomplete+e.name+e.id)&&isU(e));
const set=(e,v)=>{{Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,v);for(const n of['input','change'])e.dispatchEvent(new Event(n,{{bubbles:true}}))}};
if(u)set(u,{u});if(p)set(p,{p});return (u?1:0)+(p?2:0)}})()", o = j(&l.origin), u = j(&l.user), p = j(&l.pass))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edge_csv() {
        let t = "\u{feff}name,url,username,password,note\r\na.pl,https://a.pl/login?x=1,ja,\"a,\"\"b\nc\",\r\nb,https://b.pl:8443/,,x,\r\napp,android://abc,ja,x,\r\nc,https://c.pl/,ja,,\r\n";
        let (v, skip) = parse_csv(t).unwrap();
        assert_eq!((v.len(), skip), (2, 2));
        assert!(v[0].origin == "https://a.pl" && v[0].pass == "a,\"b\nc");
        assert_eq!(v[1].origin, "https://b.pl:8443");
        assert!(parse_csv("a,b\n1,2").is_err());
    }
    #[test]
    fn dpapi_roundtrip() {
        let s = seal(b"tajne").unwrap();
        assert!(!s.windows(5).any(|w| w == b"tajne"));
        assert_eq!(open(&s).unwrap(), b"tajne");
        let mut bad = s.clone(); let n = bad.len(); bad[n - 3] ^= 1;
        assert!(open(&bad).is_none());
    }
    #[test]
    fn exact_origin_only() {
        let l = |o: &str, p: &str| Login { origin: o.into(), user: "ja".into(), pass: p.into() };
        let mut v = Vault { items: vec![], locked: true };
        assert_eq!(v.merge(vec![l("https://bank.pl", "1"), l("https://bank.pl", "2")]), (1, 1));
        assert_eq!(v.for_origin("https://bank.pl").len(), 1);
        for o in ["http://bank.pl", "https://bank.pl.zly.test", "https://x.bank.pl", ""] { assert!(v.for_origin(o).is_empty()); }
        assert!(!v.save());
        assert!(fill_script(&l("https://a.pl", "\"</script>\n")).contains("\\\"</script>\\n"));
    }
}

#[cfg(test)]
#[test]
fn moved_to_another_pc() {
    let d = std::env::temp_dir().join("mj-sejf");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    assert!(own(&d, "sejf", "B").ends_with("sejf.bin"));
    std::fs::write(d.join("sejf.bin"), seal(b"[]").unwrap()).unwrap();
    assert!(own(&d, "sejf", "B").ends_with("sejf.bin"));
    std::fs::write(d.join("sejf.bin"), b"cudze").unwrap();
    assert!(own(&d, "sejf", "B").ends_with("sejf-B.bin"));
}
