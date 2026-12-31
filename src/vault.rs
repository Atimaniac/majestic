//! Sejf haseł: plik szyfrowany kluczem konta Windows (DPAPI) i import z pliku CSV wyeksportowanego w Edge.
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};
use crate::{cipher::dpapi, guard, sync};
use std::{path::PathBuf, time::Instant};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Login { pub origin: String, pub user: String, pub pass: String }
impl Drop for Login { fn drop(&mut self) { self.pass.zeroize(); } }

/// Plik zamknięty także kluczem strażnika.
const GUARDED: &[u8] = b"MJSTR1\0";
pub fn seal(data: &[u8]) -> Option<Vec<u8>> {
    let Some(k) = guard::key() else { return dpapi(data, true) };
    dpapi(&[GUARDED, &sync::seal(k, data, GUARDED)?].concat(), true)
}
pub fn open(data: &[u8]) -> Option<Vec<u8>> {
    let d = dpapi(data, false)?;
    match d.strip_prefix(GUARDED) { Some(b) => sync::open(guard::key()?, b, GUARDED), None => Some(d) }
}
/// Pierwszy start ze strażnikiem: pliki, które otworzyłoby samo konto Windows, dostają drugi zamek.
pub fn take_over() -> Result<(), String> {
    for n in ["klucz", "sejf", "konto"] {
        let p = file(n);
        let Some(d) = std::fs::read(&p).ok().and_then(|b| dpapi(&b, false)).map(Zeroizing::new) else { continue };
        if d.starts_with(GUARDED) { continue; }
        let b = seal(&d).ok_or("Nie mogę zaszyfrować danych kluczem strażnika.")?;
        if open(&b).map(Zeroizing::new).as_ref() != Some(&d) { return Err("Dane zaszyfrowane kluczem strażnika nie dają się otworzyć.".into()); }
        crate::store::write(&p, &b).map_err(|e| format!("Nie mogę zapisać {}: {e}", p.display()))?;
    }
    Ok(())
}

/// Zaszyfrowany plik tego konta Windows. Gdy plik należy do innego konta (przeniesiona wersja portable),
/// zostaje nietknięty, a to konto dostaje własny obok.
pub fn file(name: &str) -> std::path::PathBuf { own(crate::store::dir(), name, &std::env::var("COMPUTERNAME").unwrap_or_default()) }
fn own(d: &std::path::Path, name: &str, pc: &str) -> std::path::PathBuf {
    let p = d.join(format!("{name}.bin"));
    match std::fs::read(&p) { Ok(b) if open(&b).is_none() => d.join(format!("{name}-{pc}.bin")), _ => p }
}

const MAGIC: &[u8; 6] = b"MJPN1\0";
/// Po tylu sekundach bez używania sejf na PIN sam się zamyka.
const IDLE: u64 = 300;
pub const SHORTEST_PIN: usize = 6;

/// Sejf na PIN ma w pliku drugą warstwę: klucz powstaje z PIN-u (Argon2id), więc samo konto Windows go nie otworzy.
enum Pin { Off, Closed(Vec<u8>), Open { salt: [u8; 16], key: sync::Key, saved: Vec<u8> } }
/// Razem z hasłami zamyka się hasło kopii na Dysku Google, bo kopia też je zawiera.
#[derive(Serialize, Deserialize)]
struct Inside { items: Vec<Login>, copy_pass: Zeroizing<String> }

pub struct Vault { pub items: Vec<Login>, pub locked: bool, pub copy_pass: Zeroizing<String>, pin: Pin, used: Instant, path: PathBuf }
impl Vault {
    pub fn load() -> Self { Self::from(file("sejf")) }
    fn from(path: PathBuf) -> Self {
        let mut v = Self { items: vec![], locked: false, copy_pass: Default::default(), pin: Pin::Off, used: Instant::now(), path };
        let Ok(b) = std::fs::read(&v.path) else { return v };
        match open(&b).map(Zeroizing::new) {
            Some(d) if d.starts_with(MAGIC) => v.pin = Pin::Closed(d.to_vec()),
            Some(d) => match serde_json::from_slice(&d) { Ok(i) => v.items = i, Err(_) => v.locked = true },
            // Pliku nie da się odczytać: nie wolno go nadpisać.
            None => v.locked = true,
        }
        v
    }
    pub fn has_pin(&self) -> bool { !matches!(self.pin, Pin::Off) }
    pub fn closed(&self) -> bool { matches!(self.pin, Pin::Closed(_)) }
    pub fn touch(&mut self) { self.used = Instant::now(); }
    pub fn idle(&self) -> bool { matches!(self.pin, Pin::Open { .. }) && self.used.elapsed().as_secs() >= IDLE }
    pub fn unlock(&mut self, pin: &str) -> bool {
        let Pin::Closed(b) = &self.pin else { return false };
        let Some((salt, key, i)) = (|| {
            let salt: [u8; 16] = b.get(6..22)?.try_into().ok()?;
            let key = sync::derive(pin, &salt).ok()?;
            let j = Zeroizing::new(sync::open(&key, b.get(22..)?, &b[..22])?);
            Some((salt, key, serde_json::from_slice::<Inside>(&j).ok()?))
        })() else { return false };
        (self.items, self.copy_pass) = (i.items, i.copy_pass);
        self.pin = Pin::Open { salt, key, saved: b.clone() };
        self.touch();
        true
    }
    /// Usuwa hasła i klucz z pamięci. Bez PIN-u nie ma czego zamykać.
    pub fn close(&mut self) -> bool {
        let Pin::Open { saved, .. } = &mut self.pin else { return false };
        self.pin = Pin::Closed(std::mem::take(saved));
        self.items.clear();
        self.items.shrink_to_fit();
        self.copy_pass = Default::default();
        true
    }
    /// Ustawia, zmienia albo (None) usuwa PIN. Gdy zapis się nie uda, zostaje poprzedni stan.
    pub fn set_pin(&mut self, pin: Option<&str>) -> bool {
        if self.locked || self.closed() { return false; }
        let new = match pin {
            None => Pin::Off,
            Some(p) => {
                if p.chars().count() < SHORTEST_PIN { return false; }
                let mut salt = [0; 16];
                if getrandom::fill(&mut salt).is_err() { return false; }
                let Ok(key) = sync::derive(p, &salt) else { return false };
                Pin::Open { salt, key, saved: vec![] }
            }
        };
        let old = std::mem::replace(&mut self.pin, new);
        self.touch();
        let ok = self.save();
        if !ok { self.pin = old; }
        ok
    }
    pub fn save(&mut self) -> bool {
        if self.locked { return false; }
        let d = match &mut self.pin {
            Pin::Closed(_) => return false,
            Pin::Off => match serde_json::to_vec(&self.items) { Ok(j) => Zeroizing::new(j), Err(_) => return false },
            Pin::Open { salt, key, .. } => {
                let i = Inside { items: self.items.clone(), copy_pass: self.copy_pass.clone() };
                let Ok(j) = serde_json::to_vec(&i).map(Zeroizing::new) else { return false };
                let mut b = MAGIC.to_vec();
                b.extend(*salt);
                let Some(c) = sync::seal(key, &j, &b) else { return false };
                b.extend(c);
                Zeroizing::new(b)
            }
        };
        let ok = seal(&d).is_some_and(|b| crate::store::write(&self.path, &b).is_ok());
        if ok && let Pin::Open { saved, .. } = &mut self.pin { *saved = d.to_vec(); }
        ok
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
        let mut v = Vault::from(std::env::temp_dir().join("mj-brak-sejfu.bin"));
        v.locked = true;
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

#[cfg(test)]
#[test]
fn pin_closes_the_vault() {
    let p = std::env::temp_dir().join("mj-sejf-pin.bin");
    let _ = std::fs::remove_file(&p);
    let login = |u: &str| Login { origin: "https://a.pl".into(), user: u.into(), pass: "sekret-hasla".into() };
    let mut v = Vault::from(p.clone());
    v.merge(vec![login("a")]);
    v.copy_pass = Zeroizing::new("haslo-kopii".into());
    assert!(!v.set_pin(Some("12345")) && !v.has_pin());
    assert!(v.set_pin(Some("246810")) && v.has_pin() && !v.closed());
    v.merge(vec![login("b")]);
    assert!(v.save() && v.close() && v.closed() && v.items.is_empty() && v.copy_pass.is_empty());
    // Zamkniętego sejfu nie wolno nadpisać pustym.
    assert!(!v.save() && !v.set_pin(None) && !v.close());
    assert!(!v.unlock("000000") && v.closed());
    // Samo konto Windows otwiera tylko pierwszą warstwę.
    let d = open(&std::fs::read(&p).unwrap()).unwrap();
    for t in ["sekret-hasla", "haslo-kopii", "a.pl"] { assert!(!d.windows(t.len()).any(|w| w == t.as_bytes())); }
    let mut n = Vault::from(p.clone());
    assert!(n.closed() && !n.locked && n.unlock("246810") && n.items.len() == 2 && *n.copy_pass == "haslo-kopii");
    assert!(!n.idle());
    n.used = Instant::now().checked_sub(std::time::Duration::from_secs(IDLE)).unwrap();
    assert!(n.idle());
    assert!(n.set_pin(Some("nowe hasło sejfu")) && n.close() && !n.unlock("246810") && n.unlock("nowe hasło sejfu"));
    assert!(n.set_pin(None) && !n.has_pin());
    assert_eq!(Vault::from(p.clone()).items.len(), 2);
    let _ = std::fs::remove_file(&p);
}
