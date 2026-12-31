//! Klucz, którym silnik szyfruje sesje i dane stron. Leży w klucz.bin, zamknięty układem TPM tego komputera (jeśli jest)
//! i kontem Windows, więc skopiowany plik jest gdzie indziej bezużyteczny.
use crate::{store, vault};
use std::{path::Path, sync::OnceLock, time::Duration};
use windows::{Win32::{Foundation::NTE_BAD_KEYSET, Security::Cryptography::*}, core::{HRESULT, HSTRING, Owned}};
use zeroize::Zeroizing;

pub type Key = Zeroizing<[u8; 32]>;
const NAME: &str = "Majestic";
const PLAIN: u8 = 0;
const TPM: u8 = 1;

fn once() -> &'static Result<Key, String> {
    static K: OnceLock<Result<Key, String>> = OnceLock::new();
    K.get_or_init(|| load(&vault::file("klucz"), NAME))
}
/// TPM liczy powoli, więc klucz przygotowuje osobny wątek.
pub fn prepare() { std::thread::spawn(|| { once(); }); }
pub fn get() -> Result<&'static Key, String> { once().as_ref().map_err(Clone::clone) }

fn load(p: &Path, name: &str) -> Result<Key, String> {
    let b = match std::fs::read(p) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return make(p, name),
        Err(e) => return Err(format!("Nie mogę odczytać klucza sesji: {e}")),
    };
    let d = vault::open(&b).map(Zeroizing::new);
    let k = match d.as_deref().and_then(|d| d.split_first()) {
        Some((&PLAIN, k)) => k.try_into().ok().map(Zeroizing::new),
        Some((&TPM, k)) => {
            let mut r = tpm(name, k, false);
            for _ in 0..3 {
                if !r.as_ref().is_err_and(|e| passing(e.code())) { break; }
                std::thread::sleep(Duration::from_millis(400));
                r = tpm(name, k, false);
            }
            if r.as_ref().is_err_and(|e| passing(e.code())) {
                return Err("Układ TPM nie odpowiada, więc nie mogę otworzyć zapisanych sesji. Uruchom komputer ponownie albo włącz TPM w BIOS.".into());
            }
            r.ok().and_then(|k| k.as_slice().try_into().ok().map(Zeroizing::new))
        }
        _ => None,
    };
    if let Some(k) = k { return Ok(k); }
    // Tego klucza nikt już nie otworzy (na przykład po wyczyszczeniu TPM). Zostaje obok, a strony poproszą o nowe logowanie.
    std::fs::rename(p, p.with_extension(format!("stary-{}", store::now()))).map_err(|e| format!("Nie mogę odłożyć starego klucza sesji: {e}"))?;
    make(p, name)
}
fn make(p: &Path, name: &str) -> Result<Key, String> {
    let mut k = Key::default();
    getrandom::fill(&mut *k).map_err(|e| e.to_string())?;
    // TPM, który od razu nie oddaje tego, co dostał, nie nadaje się do przechowania klucza.
    let closed = tpm(name, &*k, true).ok().filter(|b| tpm(name, b, false).is_ok_and(|x| *x == *k.as_slice()));
    let mut d = Zeroizing::new(vec![if closed.is_some() { TPM } else { PLAIN }]);
    d.extend_from_slice(closed.as_deref().map_or(k.as_slice(), |b| b));
    let b = vault::seal(&d).ok_or("Windows nie zaszyfrował klucza sesji.")?;
    store::write(p, &b).map_err(|e| format!("Nie mogę zapisać klucza sesji: {e}"))?;
    Ok(k)
}
/// Błędy, które mijają same: TPM zajęty, jeszcze niegotowy albo wyłączony. Wtedy klucza nie wolno wymieniać.
fn passing(c: HRESULT) -> bool {
    let c = c.0 as u32;
    c == 0x8009_0030 || c & 0xFFFF_F800 == 0x8028_0800 || c & 0xFFFF_F000 == 0x8028_4000
}
/// Szyfruje albo odszyfrowuje kluczem RSA, który nigdy nie opuszcza TPM.
fn tpm(name: &str, data: &[u8], seal: bool) -> windows::core::Result<Zeroizing<Vec<u8>>> {
    unsafe {
        let mut p = Owned::new(NCRYPT_PROV_HANDLE::default());
        NCryptOpenStorageProvider(&mut *p, MS_PLATFORM_CRYPTO_PROVIDER, 0)?;
        let mut k = Owned::new(NCRYPT_KEY_HANDLE::default());
        let n = HSTRING::from(name);
        match NCryptOpenKey(*p, &mut *k, &n, CERT_KEY_SPEC(0), NCRYPT_SILENT_FLAG) {
            Err(e) if seal && e.code() == NTE_BAD_KEYSET => {
                NCryptCreatePersistedKey(*p, &mut *k, BCRYPT_RSA_ALGORITHM, &n, CERT_KEY_SPEC(0), NCRYPT_FLAGS(0))?;
                NCryptSetProperty((*k).into(), NCRYPT_LENGTH_PROPERTY, &2048u32.to_le_bytes(), NCRYPT_FLAGS(0))?;
                NCryptFinalizeKey(*k, NCRYPT_SILENT_FLAG)?;
            }
            r => r?,
        }
        let pad = BCRYPT_OAEP_PADDING_INFO { pszAlgId: BCRYPT_SHA256_ALGORITHM, ..Default::default() };
        let pad = Some(&pad as *const _ as *const _);
        let mut out = Zeroizing::new(vec![0u8; 512]);
        let mut n = 0;
        let flags = NCRYPT_FLAGS(NCRYPT_PAD_OAEP_FLAG.0 | NCRYPT_SILENT_FLAG.0);
        if seal { NCryptEncrypt(*k, Some(data), pad, Some(&mut out), &mut n, flags)?; } else { NCryptDecrypt(*k, Some(data), pad, Some(&mut out), &mut n, flags)?; }
        out.truncate(n as usize);
        Ok(out)
    }
}

#[cfg(test)]
#[test]
fn key_survives_and_is_replaced_only_when_lost() {
    let d = std::env::temp_dir().join("mj-klucz");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let (p, name) = (d.join("klucz.bin"), "Majestic-test");
    let a = load(&p, name).unwrap();
    assert!(*a != [0; 32] && *load(&p, name).unwrap() == *a);
    let raw = std::fs::read(&p).unwrap();
    assert!(!raw.windows(32).any(|w| w == a.as_slice()));
    let kind = vault::open(&raw).unwrap()[0];
    println!("TPM: {}", kind == TPM);
    // Zniknięcie klucza z TPM: nowy klucz, stary plik zostaje obok.
    if kind == TPM {
        unsafe {
            let mut p = Owned::new(NCRYPT_PROV_HANDLE::default());
            NCryptOpenStorageProvider(&mut *p, MS_PLATFORM_CRYPTO_PROVIDER, 0).unwrap();
            let mut k = NCRYPT_KEY_HANDLE::default();
            NCryptOpenKey(*p, &mut k, &HSTRING::from(name), CERT_KEY_SPEC(0), NCRYPT_SILENT_FLAG).unwrap();
            NCryptDeleteKey(k, 0).unwrap();
        }
    } else { std::fs::write(&p, b"zepsuty").unwrap(); }
    assert!(*load(&p, name).unwrap() != *a);
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
    if kind == TPM {
        unsafe {
            let mut p = Owned::new(NCRYPT_PROV_HANDLE::default());
            NCryptOpenStorageProvider(&mut *p, MS_PLATFORM_CRYPTO_PROVIDER, 0).unwrap();
            let mut k = NCRYPT_KEY_HANDLE::default();
            NCryptOpenKey(*p, &mut k, &HSTRING::from(name), CERT_KEY_SPEC(0), NCRYPT_SILENT_FLAG).unwrap();
            NCryptDeleteKey(k, 0).unwrap();
        }
    }
    assert!(passing(HRESULT(0x8028_4008u32 as i32)) && passing(HRESULT(0x8028_0800u32 as i32)) && !passing(NTE_BAD_KEYSET) && !passing(HRESULT(0x8028_009Fu32 as i32)));
}
