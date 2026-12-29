//! Konto Majestic: kopia profilu zaszyfrowana hasłem użytkownika, trzymana w ukrytym folderze aplikacji na jego Dysku Google.
use crate::{store::*, vault::{self, Login}};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::{Aead, Payload}};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{io::{Read, Write}, net::TcpListener, time::{Duration, Instant}};
use zeroize::Zeroize;

type Res<T> = Result<T, String>;
const MAGIC: &[u8; 6] = b"MJST1\0";
const FILE: &str = "majestic-profil.bin";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub nick: String,
    pub pass: String,
    pub email: String,
    pub refresh: String,
    pub client_id: String,
    pub client_secret: String,
    pub with_passwords: bool,
    pub with_history: bool,
    pub last: i64,
}
impl Account {
    pub fn load() -> Self {
        std::fs::read(dir().join("konto.bin")).ok().and_then(|b| vault::open(&b)).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) -> bool {
        let Ok(mut j) = serde_json::to_vec(self) else { return false };
        let s = vault::seal(&j);
        j.zeroize();
        s.is_some_and(|b| write(&dir().join("konto.bin"), &b).is_ok())
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub nick: String,
    pub settings: Settings,
    pub bookmarks: Vec<Bookmark>,
    pub tabs: Vec<String>,
    pub history: Vec<Visit>,
    pub logins: Vec<Login>,
}

fn random<const N: usize>() -> [u8; N] { let mut b = [0; N]; getrandom::fill(&mut b).expect("losowość systemu"); b }

fn cipher(pass: &str, salt: &[u8]) -> Res<XChaCha20Poly1305> {
    let mut k = [0u8; 32];
    let p = Params::new(64 * 1024, 3, 1, Some(32)).map_err(|e| e.to_string())?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, p).hash_password_into(pass.as_bytes(), salt, &mut k).map_err(|e| e.to_string())?;
    let c = XChaCha20Poly1305::new_from_slice(&k).map_err(|e| e.to_string());
    k.zeroize();
    c
}
pub fn encrypt(p: &Profile, pass: &str) -> Res<Vec<u8>> {
    let (salt, nonce) = (random::<16>(), random::<24>());
    let mut head = MAGIC.to_vec();
    head.extend(salt);
    let mut j = serde_json::to_vec(p).map_err(|e| e.to_string())?;
    let ct = cipher(pass, &salt)?.encrypt(&nonce.into(), Payload { msg: &j, aad: &head }).map_err(|_| "Błąd szyfrowania.".to_string());
    j.zeroize();
    head.extend(nonce);
    head.extend(ct?);
    Ok(head)
}
pub fn decrypt(b: &[u8], pass: &str) -> Res<Profile> {
    if b.len() < 46 + 16 || &b[..6] != MAGIC { return Err("To nie jest kopia Majestic.".into()); }
    let nonce: [u8; 24] = b[22..46].try_into().map_err(|_| "Uszkodzona kopia.")?;
    let mut j = cipher(pass, &b[6..22])?.decrypt(&nonce.into(), Payload { msg: &b[46..], aad: &b[..22] })
        .map_err(|_| "Nie da się otworzyć kopii: inne hasło profilu albo uszkodzony plik.".to_string())?;
    let r = serde_json::from_slice(&j).map_err(|e| e.to_string());
    j.zeroize();
    r
}

/// Adresy Google; w testach podstawiany jest lokalny serwer.
#[derive(Clone)]
pub struct Api { pub auth: String, pub token: String, pub base: String, https: bool }
impl Default for Api {
    fn default() -> Self {
        Self { auth: "https://accounts.google.com/o/oauth2/v2/auth".into(), token: "https://oauth2.googleapis.com/token".into(), base: "https://www.googleapis.com".into(), https: true }
    }
}
impl Api {
    fn agent(&self) -> ureq::Agent { ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).https_only(self.https).build().into() }
}
fn net(e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(400 | 401) => "Google odrzucił dostęp. Połącz konto ponownie.".into(),
        ureq::Error::StatusCode(403) => "Google odmówił. Sprawdź, czy w konsoli jest włączone Google Drive API.".into(),
        ureq::Error::StatusCode(c) => format!("Google zwrócił błąd {c}."),
        _ => "Brak połączenia z Google.".into(),
    }
}

/// Plik klienta OAuth z konsoli Google (typ "installed").
pub fn read_client(t: &str) -> Res<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(t).map_err(|_| "To nie jest plik JSON.")?;
    let c = v.get("installed").ok_or("Potrzebny jest klient typu: aplikacja komputerowa.")?;
    let g = |k: &str| c.get(k).and_then(|x| x.as_str()).map(str::to_string);
    Ok((g("client_id").ok_or("W pliku brak client_id.")?, g("client_secret").unwrap_or_default()))
}

/// Logowanie w domyślnej przeglądarce z PKCE. Zwraca (refresh token, e-mail).
pub fn link(api: &Api, id: &str, secret: &str, browse: impl Fn(&str), wait: Duration) -> Res<(String, String)> {
    let l = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let redirect = format!("http://127.0.0.1:{}", l.local_addr().map_err(|e| e.to_string())?.port());
    let (ver, state) = (B64.encode(random::<32>()), B64.encode(random::<16>()));
    let chal = B64.encode(Sha256::digest(ver.as_bytes()));
    let u = url::Url::parse_with_params(&api.auth, [("client_id", id), ("redirect_uri", &redirect), ("response_type", "code"),
        ("scope", "openid email https://www.googleapis.com/auth/drive.appdata"), ("code_challenge", &chal), ("code_challenge_method", "S256"),
        ("state", &state), ("access_type", "offline"), ("prompt", "consent")]).map_err(|e| e.to_string())?;
    browse(u.as_str());
    l.set_nonblocking(true).map_err(|e| e.to_string())?;
    let end = Instant::now() + wait;
    let code = loop {
        if Instant::now() > end { return Err("Minął czas na logowanie w Google.".into()); }
        let Ok((mut s, _)) = l.accept() else { std::thread::sleep(Duration::from_millis(100)); continue };
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
        let mut b = [0u8; 8192];
        let n = s.read(&mut b).unwrap_or(0);
        let line = String::from_utf8_lossy(&b[..n]).split_whitespace().nth(1).unwrap_or("").to_string();
        let q: std::collections::HashMap<String, String> = url::Url::parse(&format!("{redirect}{line}")).map(|u| u.query_pairs().into_owned().collect()).unwrap_or_default();
        let ours = q.get("state") == Some(&state);
        let msg = if ours && q.contains_key("code") { "Gotowe. Wróć do Majestic." } else { "Logowanie nie powiodło się." };
        let body = format!("<!doctype html><meta charset=utf-8><body style='background:#06100a;color:#3dff8f;font:20px Consolas;padding:60px'>MAJESTIC<p>{msg}");
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        if !ours { continue; }
        match q.get("code") { Some(c) => break c.clone(), None => return Err("Nie wyrażono zgody w Google.".into()) }
    };
    let v: serde_json::Value = api.agent().post(&api.token).send_form([("client_id", id), ("client_secret", secret), ("code", &code), ("code_verifier", &ver),
        ("grant_type", "authorization_code"), ("redirect_uri", &redirect)]).map_err(net)?.body_mut().read_json().map_err(net)?;
    let refresh = v["refresh_token"].as_str().ok_or("Google nie dał stałego dostępu. Spróbuj ponownie.")?.to_string();
    let email = v["id_token"].as_str().and_then(|t| t.split('.').nth(1)).and_then(|p| B64.decode(p).ok())
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|j| j["email"].as_str().map(str::to_string)).unwrap_or_else(|| "połączone".into());
    Ok((refresh, email))
}

fn access(api: &Api, a: &Account) -> Res<String> {
    let v: serde_json::Value = api.agent().post(&api.token).send_form([("client_id", a.client_id.as_str()), ("client_secret", &a.client_secret),
        ("refresh_token", &a.refresh), ("grant_type", "refresh_token")]).map_err(net)?.body_mut().read_json().map_err(net)?;
    Ok(format!("Bearer {}", v["access_token"].as_str().ok_or("Google nie dał dostępu.")?))
}
fn find(api: &Api, tok: &str) -> Res<Option<String>> {
    let v: serde_json::Value = api.agent().get(format!("{}/drive/v3/files", api.base)).header("Authorization", tok)
        .query("spaces", "appDataFolder").query("q", format!("name='{FILE}'")).query("orderBy", "modifiedTime desc").query("fields", "files(id)")
        .call().map_err(net)?.body_mut().read_json().map_err(net)?;
    Ok(v["files"][0]["id"].as_str().map(str::to_string))
}
pub fn push(api: &Api, a: &Account, p: &Profile) -> Res<()> {
    let blob = encrypt(p, &a.pass)?;
    let tok = access(api, a)?;
    let id = match find(api, &tok)? {
        Some(id) => id,
        None => {
            let v: serde_json::Value = api.agent().post(format!("{}/drive/v3/files", api.base)).header("Authorization", &tok)
                .send_json(serde_json::json!({"name": FILE, "parents": ["appDataFolder"]})).map_err(net)?.body_mut().read_json().map_err(net)?;
            v["id"].as_str().ok_or("Google nie utworzył pliku.")?.to_string()
        }
    };
    api.agent().patch(format!("{}/upload/drive/v3/files/{id}", api.base)).query("uploadType", "media").header("Authorization", &tok)
        .header("Content-Type", "application/octet-stream").send(&blob[..]).map_err(net)?;
    Ok(())
}
pub fn pull(api: &Api, a: &Account) -> Res<Profile> {
    let tok = access(api, a)?;
    let id = find(api, &tok)?.ok_or("Na tym koncie Google nie ma jeszcze kopii.")?;
    let b = api.agent().get(format!("{}/drive/v3/files/{id}", api.base)).query("alt", "media").header("Authorization", &tok)
        .call().map_err(net)?.body_mut().with_config().limit(100 << 20).read_to_vec().map_err(net)?;
    decrypt(&b, &a.pass)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    fn profile() -> Profile {
        Profile { nick: "ja".into(), bookmarks: default_bookmarks(), logins: vec![Login { origin: "https://a.pl".into(), user: "u".into(), pass: "sekret".into() }], ..Default::default() }
    }
    #[test]
    fn encryption() {
        let b = encrypt(&profile(), "dobre haslo 1").unwrap();
        assert!(!b.windows(6).any(|w| w == b"sekret"));
        assert!(decrypt(&b, "dobre haslo 1").unwrap().logins[0].pass == "sekret");
        assert!(decrypt(&b, "zle haslo 123").is_err());
        for i in [7, 30, b.len() - 1] { let mut x = b.clone(); x[i] ^= 1; assert!(decrypt(&x, "dobre haslo 1").is_err()); }
        assert!(decrypt(b"MJST1", "x").is_err());
    }
    /// Udawany Google: logowanie, wymiana kodu, zapis i odczyt pliku.
    #[test]
    fn whole_google_flow() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let file: Arc<Mutex<Option<Vec<u8>>>> = Default::default();
        let f2 = file.clone();
        std::thread::spawn(move || for s in l.incoming() {
            let mut s = s.unwrap();
            let (mut b, mut t) = (vec![], [0u8; 65536]);
            let (head, need) = loop {
                let n = s.read(&mut t).unwrap(); if n == 0 { break (String::new(), 0) } b.extend(&t[..n]);
                if let Some(i) = b.windows(4).position(|w| w == b"\r\n\r\n") {
                    let h = String::from_utf8_lossy(&b[..i]).to_string();
                    let n = h.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").and_then(|v| v.parse::<usize>().ok())).unwrap_or(0);
                    b.drain(..i + 4); break (h, n);
                }
            };
            while b.len() < need { let n = s.read(&mut t).unwrap(); b.extend(&t[..n]); }
            let body = String::from_utf8_lossy(&b).to_string();
            let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
            let out: Vec<u8> = if path == "/token" {
                if body.contains("authorization_code") { assert!(body.contains("code_verifier=") && body.contains("code=KOD")); }
                format!("{{\"access_token\":\"T\",\"refresh_token\":\"R\",\"id_token\":\"x.{}.y\"}}", B64.encode("{\"email\":\"ja@test\"}")).into_bytes()
            } else {
                assert!(head.to_lowercase().contains("authorization: bearer t"));
                if head.starts_with("PATCH") { *f2.lock().unwrap() = Some(b.clone()); b"{}".to_vec() }
                else if head.starts_with("POST") { b"{\"id\":\"1\"}".to_vec() }
                else if path.contains("alt=media") { f2.lock().unwrap().clone().unwrap() }
                else if f2.lock().unwrap().is_some() { b"{\"files\":[{\"id\":\"1\"}]}".to_vec() } else { b"{\"files\":[]}".to_vec() }
            };
            write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len()).unwrap();
            s.write_all(&out).unwrap();
        });
        let api = Api { auth: format!("{base}/auth"), token: format!("{base}/token"), base, https: false };
        let (r, mail) = link(&api, "id", "s", |u| {
            let u = url::Url::parse(u).unwrap();
            let q: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
            assert_eq!(q["code_challenge_method"], "S256");
            let back = q["redirect_uri"].clone(); let st = q["state"].clone();
            std::thread::spawn(move || {
                // Obca odpowiedź ze złym "state" nie może przejść.
                let _ = ureq::get(format!("{back}/?state=zly&code=OBCY")).call();
                let _ = ureq::get(format!("{back}/?state={st}&code=KOD")).call();
            });
        }, Duration::from_secs(10)).unwrap();
        assert_eq!((r.as_str(), mail.as_str()), ("R", "ja@test"));
        let mut a = Account { pass: "dobre haslo 1".into(), refresh: r, client_id: "id".into(), ..Default::default() };
        assert!(pull(&api, &a).is_err());
        push(&api, &a, &profile()).unwrap();
        assert!(!file.lock().unwrap().as_ref().unwrap().windows(6).any(|w| w == b"sekret"));
        assert!(pull(&api, &a).unwrap().logins[0].pass == "sekret");
        a.pass = "inne haslo 99".into();
        assert!(pull(&api, &a).is_err());
    }
    #[test]
    fn client_file() {
        assert_eq!(read_client(r#"{"installed":{"client_id":"a","client_secret":"b"}}"#).unwrap(), ("a".into(), "b".into()));
        assert!(read_client(r#"{"web":{"client_id":"a"}}"#).is_err());
    }
}
