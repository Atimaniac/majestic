//! Strażnik: usługa Windows, która trzyma drugi klucz do danych Majestic i oddaje go tylko oknu, które sama uruchomiła.
//! Ten plik jest wspólny dla okna i usługi (src/bin/straznik.rs): opis instalacji, rozmowa przez rurę i podpisy w TPM.
//! Bez instalacji strażnika nie ma, a sesje przypięte do komputera podpisuje wątek w oknie Majestic.
use crate::cipher::{self, Key};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::File, io::{self, Read, Write}, os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle}, path::PathBuf, sync::OnceLock, time::{Duration, Instant}};
use windows::{Win32::{Foundation::*, Security::{*, Authorization::*, Cryptography::*}, Storage::FileSystem::*, System::{Pipes::*, Threading::GetCurrentProcessId}}, core::{HSTRING, Owned, PCWSTR, w}};
use zeroize::Zeroizing;

/// Leży obok programu, w folderze, który może zmienić tylko administrator.
#[derive(Clone, Serialize, Deserialize)]
pub struct Config {
    /// Nazwa usługi i rury.
    pub name: String,
    /// Zmienne środowiska dla okna. Te od użytkownika strażnik pomija.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}
pub fn folder() -> Option<PathBuf> { Some(std::env::current_exe().ok()?.parent()?.to_path_buf()) }
/// None: wersja portable, bez strażnika.
pub fn config() -> Option<Result<Config, String>> {
    match std::fs::read(folder()?.join("straznik.json")) {
        Ok(b) => Some(serde_json::from_slice(&b).map_err(|e| format!("Plik straznik.json jest uszkodzony: {e}"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => Some(Err(format!("Nie mogę odczytać straznik.json: {e}"))),
    }
}
pub fn pipe_name(c: &Config) -> HSTRING { HSTRING::from(format!(r"\\.\pipe\{}", c.name)) }
/// Odczyt i zapis bez prawa FILE_CREATE_PIPE_INSTANCE, z którym obcy program mógłby podstawić własny koniec rury.
pub const PIPE_RIGHTS: u32 = 0x12019b;

// Prośba: długość (u32), rodzaj, treść. Odpowiedź tak samo, z YES albo NO zamiast rodzaju. Tym samym mówi Hub (DeviceBoundSessions.cpp).
pub const NO: u8 = 0;
pub const YES: u8 = 1;
/// Nowy klucz podpisu w TPM. Odpowiedź: X i Y (64 bajty), potem zamknięty klucz do przechowania.
pub const NEW: u8 = 1;
/// Długość zamkniętego klucza (u16), klucz, treść do podpisania. Odpowiedź: 64 bajty podpisu ES256.
pub const SIGN: u8 = 2;
/// Klucz danych, tylko dla okna.
pub const KEY: u8 = 3;
/// Od teraz to połączenie służy tylko do podpisów. Można je oddać silnikowi.
pub const LIMIT: u8 = 4;
/// Uruchom okno z tymi argumentami (JSON).
pub const START: u8 = 5;
const LONGEST: usize = 1 << 16;

pub fn send(f: &mut impl Write, kind: u8, d: &[u8]) -> io::Result<()> {
    let mut b = Zeroizing::new(((d.len() + 1) as u32).to_le_bytes().to_vec());
    b.push(kind);
    b.extend_from_slice(d);
    f.write_all(&b)
}
pub fn recv(f: &mut impl Read) -> io::Result<(u8, Zeroizing<Vec<u8>>)> {
    let mut n = [0; 4];
    f.read_exact(&mut n)?;
    let n = u32::from_le_bytes(n) as usize;
    if n == 0 || n > LONGEST { return Err(io::ErrorKind::InvalidData.into()); }
    let mut kind = [0];
    f.read_exact(&mut kind)?;
    let mut d = Zeroizing::new(vec![0; n - 1]);
    f.read_exact(&mut d)?;
    Ok((kind[0], d))
}
pub fn ask(f: &mut File, kind: u8, d: &[u8]) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    send(f, kind, d)?;
    let (r, d) = recv(f)?;
    Ok((r == YES).then_some(d))
}

/// Co wolno po drugiej stronie połączenia.
#[derive(Default)]
pub struct Rights { pub key: Option<Key>, pub wrap: Option<Key> }
/// Odpowiada, dopóki druga strona nie zamknie rury.
pub fn serve(f: &mut File, mut r: Rights, start: impl Fn(&File, Vec<String>) -> Result<(), String>) {
    while let Ok((kind, d)) = recv(f) {
        let a: Option<Zeroizing<Vec<u8>>> = match kind {
            NEW => r.wrap.as_ref().and_then(new_key).map(Zeroizing::new),
            SIGN => r.wrap.as_ref().and_then(|w| {
                let n = u16::from_le_bytes([*d.first()?, *d.get(1)?]) as usize;
                sign(w, d.get(2..2 + n)?, d.get(2 + n..)?)
            }).map(Zeroizing::new),
            KEY => r.key.as_ref().map(|k| Zeroizing::new(k.to_vec())),
            LIMIT => { r.key = None; r.wrap.is_some().then(Default::default) }
            START => match serde_json::from_slice(&d).map_err(|e| e.to_string()).and_then(|a| start(f, a)) {
                Ok(()) => Some(Default::default()),
                Err(e) => { if send(f, NO, e.as_bytes()).is_err() { return; } continue; }
            },
            _ => None,
        };
        if send(f, if a.is_some() { YES } else { NO }, a.as_ref().map_or(&[], |a| &a[..])).is_err() { return; }
    }
}

const SIGN_HEAD: &[u8] = b"majestic podpis";
/// Klucz prywatny powstaje w TPM i nigdy go nie opuszcza jawnie. Na dysk idzie kopia, którą otworzy tylko ten sam TPM,
/// zamknięta jeszcze kluczem strażnika, żeby nie podpisywał nią żaden inny program.
fn new_key(wrap: &Key) -> Option<Vec<u8>> {
    unsafe {
        let mut p = Owned::new(NCRYPT_PROV_HANDLE::default());
        NCryptOpenStorageProvider(&mut *p, MS_PLATFORM_CRYPTO_PROVIDER, 0).ok()?;
        let mut k = Owned::new(NCRYPT_KEY_HANDLE::default());
        NCryptCreatePersistedKey(*p, &mut *k, BCRYPT_ECDSA_P256_ALGORITHM, PCWSTR::null(), CERT_KEY_SPEC(0), NCRYPT_FLAGS(0)).ok()?;
        NCryptFinalizeKey(*k, NCRYPT_SILENT_FLAG).ok()?;
        let public = export(*k, BCRYPT_ECCPUBLIC_BLOB)?;
        // Nagłówek BCRYPT_ECCKEY_BLOB: rodzaj i długość współrzędnej.
        if public.len() != 8 + 64 { return None; }
        let mut out = public[8..].to_vec();
        out.extend(cipher::seal(wrap, &export(*k, BCRYPT_OPAQUE_KEY_BLOB)?, SIGN_HEAD)?);
        Some(out)
    }
}
unsafe fn export(k: NCRYPT_KEY_HANDLE, kind: PCWSTR) -> Option<Vec<u8>> {
    let mut b = vec![0; 4096];
    let mut n = 0;
    unsafe { NCryptExportKey(k, None, kind, None, Some(&mut b), &mut n, NCRYPT_FLAGS(0)).ok()?; }
    b.truncate(n as usize);
    Some(b)
}
fn sign(wrap: &Key, key: &[u8], msg: &[u8]) -> Option<Vec<u8>> {
    let key = cipher::open(wrap, key, SIGN_HEAD)?;
    unsafe {
        let mut p = Owned::new(NCRYPT_PROV_HANDLE::default());
        NCryptOpenStorageProvider(&mut *p, MS_PLATFORM_CRYPTO_PROVIDER, 0).ok()?;
        let mut k = Owned::new(NCRYPT_KEY_HANDLE::default());
        NCryptImportKey(*p, None, BCRYPT_OPAQUE_KEY_BLOB, None, &mut *k, &key, NCRYPT_SILENT_FLAG).ok()?;
        let mut s = vec![0; 64];
        let mut n = 0;
        NCryptSignHash(*k, None, &Sha256::digest(msg), Some(&mut s), &mut n, NCRYPT_SILENT_FLAG).ok()?;
        (n == 64).then_some(s)
    }
}

/// Dwa końce rury w tym samym programie. Drugi może odziedziczyć silnik.
fn pair() -> windows::core::Result<(File, OwnedHandle)> {
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:P(A;;GA;;;OW)"), SDDL_REVISION_1, &mut sd, None)?;
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() };
        let r = (|| {
            let id: String = cipher::random::<16>().iter().map(|b| format!("{b:02x}")).collect();
            let name = HSTRING::from(format!(r"\\.\pipe\majestic-podpis-{id}"));
            let s = CreateNamedPipeW(&name, PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS, 1, 1 << 16, 1 << 16, 0, Some(&sa));
            if s.is_invalid() { return Err(windows::core::Error::from_thread()); }
            let s = File::from_raw_handle(s.0);
            let c = OwnedHandle::from_raw_handle(CreateFileW(&name, (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_NONE, Some(&sa), OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None)?.0);
            let mut pid = 0;
            GetNamedPipeClientProcessId(HANDLE(s.as_raw_handle()), &mut pid)?;
            if pid != GetCurrentProcessId() { return Err(E_ACCESSDENIED.into()); }
            Ok((s, c))
        })();
        LocalFree(Some(HLOCAL(sd.0)));
        r
    }
}

struct Session { config: Config, key: Key }
static S: OnceLock<Session> = OnceLock::new();
/// Klucz strażnika, jeśli to okno uruchomił strażnik.
pub fn key() -> Option<&'static Key> { S.get().map(|s| &s.key) }

fn connect(c: &Config) -> Result<File, String> {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        let r = unsafe { CreateFileW(&pipe_name(c), PIPE_RIGHTS, FILE_SHARE_NONE, None, OPEN_EXISTING, SECURITY_SQOS_PRESENT | SECURITY_IMPERSONATION, None) };
        match r {
            Ok(h) => {
                let f = unsafe { File::from_raw_handle(h.0) };
                return if system_owns(&f) { Ok(f) } else { Err("Strażnika Majestic udaje inny program. Uruchom komputer ponownie i przeskanuj go antywirusem.".into()) };
            }
            // Usługa mogła jeszcze nie wstać po starcie Windows.
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("Strażnik Majestic nie działa. Uruchom komputer ponownie, a jeśli to nie pomoże, zainstaluj Majestic jeszcze raz.\n\n{}", e.message())),
        }
    }
}
fn system_owns(f: &File) -> bool {
    unsafe {
        let (mut o, mut sd) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
        if GetSecurityInfo(HANDLE(f.as_raw_handle()), SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, Some(&mut o), None, None, None, Some(&mut sd)).is_err() { return false; }
        let r = IsWellKnownSid(o, WinLocalSystemSid).as_bool();
        LocalFree(Some(HLOCAL(sd.0)));
        r
    }
}
/// Prawda: to okno uruchomił strażnik i dał mu klucz. Fałsz: strażnik uruchomił właściwe okno, a ten program ma się skończyć.
pub fn enter(c: Config) -> Result<bool, String> {
    let e = |e: io::Error| format!("Strażnik Majestic przerwał rozmowę: {e}");
    let mut f = connect(&c)?;
    if let Some(k) = ask(&mut f, KEY, &[]).map_err(e)? {
        let key = <[u8; 32]>::try_from(&k[..]).map(Zeroizing::new).map_err(|_| "Strażnik Majestic dał zły klucz.")?;
        let _ = S.set(Session { config: c, key });
        return Ok(true);
    }
    unsafe { let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(windows::Win32::UI::WindowsAndMessaging::ASFW_ANY); }
    send(&mut f, START, &serde_json::to_vec(&std::env::args().skip(1).collect::<Vec<_>>()).unwrap_or_default()).map_err(e)?;
    match recv(&mut f).map_err(e)? {
        (YES, _) => Ok(false),
        (_, m) => Err(format!("Strażnik nie uruchomił Majestic.\n\n{}", String::from_utf8_lossy(&m))),
    }
}
/// Połączenie, przez które silnik prosi o podpisy sesji. Klucza danych już przez nie nie dostanie.
pub fn for_engine(profile: &Key) -> Option<OwnedHandle> {
    let h: OwnedHandle = match S.get() {
        Some(s) => { let mut f = connect(&s.config).ok()?; ask(&mut f, LIMIT, &[]).ok()??; f.into() }
        None => {
            let (mut f, h) = pair().ok()?;
            let wrap = Zeroizing::new(Sha256::new().chain_update(SIGN_HEAD).chain_update(&profile[..]).finalize().into());
            std::thread::spawn(move || serve(&mut f, Rights { key: None, wrap: Some(wrap) }, |_, _| Err("Bez strażnika.".into())));
            h
        }
    };
    unsafe { SetHandleInformation(HANDLE(h.as_raw_handle()), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT).ok()?; }
    Some(h)
}

#[cfg(test)]
#[test]
fn signs_only_with_its_own_keys() {
    let (mut s, c) = pair().unwrap();
    let wrap = Key::new(cipher::random());
    let w = wrap.clone();
    let t = std::thread::spawn(move || serve(&mut s, Rights { key: Some(Key::new([7; 32])), wrap: Some(w) }, |_, a| if a == ["x"] { Ok(()) } else { Err("nie".into()) }));
    let mut c = File::from(c);
    assert!(ask(&mut c, START, br#"["x"]"#).unwrap().is_some() && ask(&mut c, START, b"[]").unwrap().is_none() && ask(&mut c, START, b"{").unwrap().is_none());
    assert_eq!(ask(&mut c, KEY, &[]).unwrap().unwrap()[..], [7; 32]);
    assert!(ask(&mut c, LIMIT, &[]).unwrap().is_some() && ask(&mut c, KEY, &[]).unwrap().is_none());
    assert!(ask(&mut c, SIGN, &[9, 0, 1]).unwrap().is_none() && ask(&mut c, SIGN, &[]).unwrap().is_none() && ask(&mut c, 99, &[]).unwrap().is_none());
    let Some(k) = ask(&mut c, NEW, &[]).unwrap() else {
        let mut p = NCRYPT_PROV_HANDLE::default();
        assert!(unsafe { NCryptOpenStorageProvider(&mut p, MS_PLATFORM_CRYPTO_PROVIDER, 0) }.is_err(), "TPM jest, a klucz nie powstał");
        println!("TPM: brak");
        return;
    };
    let (xy, k) = k.split_at(64);
    let msg = [&(k.len() as u16).to_le_bytes()[..], k, b"tresc"].concat();
    let sig = ask(&mut c, SIGN, &msg).unwrap().unwrap();
    unsafe {
        let mut a = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(&mut a, BCRYPT_ECDSA_P256_ALGORITHM, None, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0)).ok().unwrap();
        let mut b = BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes().to_vec();
        b.extend(32u32.to_le_bytes());
        b.extend(xy);
        let mut h = BCRYPT_KEY_HANDLE::default();
        BCryptImportKeyPair(a, None, BCRYPT_ECCPUBLIC_BLOB, &mut h, &b, 0).ok().unwrap();
        assert!(BCryptVerifySignature(h, None, &Sha256::digest(b"tresc"), &sig, BCRYPT_FLAGS(0)).is_ok());
        assert!(BCryptVerifySignature(h, None, &Sha256::digest(b"inna"), &sig, BCRYPT_FLAGS(0)).is_err());
    }
    assert!(sign(&Key::new([1; 32]), k, b"tresc").is_none());
    drop(c);
    t.join().unwrap();
}
