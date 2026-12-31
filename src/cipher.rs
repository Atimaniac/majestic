//! Szyfrowanie wspólne dla przeglądarki i strażnika.
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::{Aead, Payload}};
use windows::{Win32::{Foundation::{HLOCAL, LocalFree}, Security::Cryptography::*}, core::PCWSTR};
use zeroize::{Zeroize, Zeroizing};

pub type Key = Zeroizing<[u8; 32]>;
pub fn random<const N: usize>() -> [u8; N] { let mut b = [0; N]; getrandom::fill(&mut b).expect("losowość systemu"); b }
fn cipher(k: &Key) -> Option<XChaCha20Poly1305> { XChaCha20Poly1305::new_from_slice(&k[..]).ok() }
/// Losowy nonce i szyfrogram. Nagłówek jest jawny, ale też nie da się go zmienić.
pub fn seal(k: &Key, msg: &[u8], head: &[u8]) -> Option<Vec<u8>> {
    let nonce = random::<24>();
    let mut b = nonce.to_vec();
    b.extend(cipher(k)?.encrypt(&nonce.into(), Payload { msg, aad: head }).ok()?);
    Some(b)
}
pub fn open(k: &Key, b: &[u8], head: &[u8]) -> Option<Vec<u8>> {
    let (nonce, msg) = b.split_at_checked(24)?;
    let nonce: [u8; 24] = nonce.try_into().ok()?;
    cipher(k)?.decrypt(&nonce.into(), Payload { msg, aad: head }).ok()
}
/// Szyfruje albo odszyfrowuje kluczem konta Windows, na którym działa program.
pub fn dpapi(data: &[u8], enc: bool) -> Option<Vec<u8>> {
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
