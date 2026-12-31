//! Uruchomienie Huba i rura, którą Windows przekazuje uchwyty między procesami.
use libipc_rust::{Attachment, Decoder, Encoder, cpp_connection::RawAttachment, transport::Transport, transport_windows::{BlockingChannel, DescriptorKind, OwnedDescriptor}};
use std::{io, os::windows::{io::{AsRawHandle, FromRawHandle, OwnedHandle}}, path::Path, sync::OnceLock};
use windows::{Win32::{Foundation::*, Security::{Authorization::*, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES}, Storage::FileSystem::*, System::{Console::*, Pipes::*, Threading::*}}, core::{HSTRING, w}};

/// Dwa końce jednej rury. Otworzyć ją może tylko użytkownik, który ją utworzył.
fn duplex_pipe() -> windows::core::Result<(HANDLE, HANDLE)> {
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:P(A;;GA;;;OW)"), SDDL_REVISION_1, &mut sd, None)?;
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() };
        let pipe = open_pipe(&sa);
        LocalFree(Some(HLOCAL(sd.0)));
        pipe
    }
}
unsafe fn open_pipe(sa: &SECURITY_ATTRIBUTES) -> windows::core::Result<(HANDLE, HANDLE)> {
    use std::hash::{BuildHasher, Hasher};
    let name = HSTRING::from(format!(r"\\.\pipe\majestic-{}-{:016x}", std::process::id(), std::hash::RandomState::new().build_hasher().finish()));
    unsafe {
        let server = CreateNamedPipeW(&name, PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 1 << 20, 1 << 20, 0, Some(sa));
        if server.is_invalid() { return Err(windows::core::Error::from_thread()); }
        let client = CreateFileW(&name, (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_NONE, Some(sa), OPEN_EXISTING, FILE_FLAG_OVERLAPPED, None).inspect_err(|_| { let _ = CloseHandle(server); })?;
        // Nazwę zna tylko ten proces, ale obcy nie może dostać końca rury, nawet gdyby ją odgadł.
        let mut pid = 0;
        if GetNamedPipeClientProcessId(server, &mut pid).is_err() || pid != std::process::id() {
            let _ = CloseHandle(server);
            let _ = CloseHandle(client);
            return Err(E_ACCESSDENIED.into());
        }
        Ok((server, client))
    }
}
fn own(h: HANDLE) -> OwnedDescriptor { OwnedDescriptor::from_overlapped_handle(unsafe { OwnedHandle::from_raw_handle(h.0) }) }

/// Rura, z której Hub odczyta klucz baz profilu. Mieści się w niej cały, więc zapis nie czeka na czytającego.
fn key_pipe(key: &[u8; 32]) -> io::Result<HANDLE> {
    let (mut r, mut w) = (HANDLE::default(), HANDLE::default());
    unsafe {
        CreatePipe(&mut r, &mut w, None, 64)?;
        let sent = WriteFile(w, Some(key), None, None);
        let _ = CloseHandle(w);
        sent.and_then(|_| SetHandleInformation(r, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)).inspect_err(|_| { let _ = CloseHandle(r); })?;
    }
    Ok(r)
}
/// Uruchamia Hub obok łącznika i zwraca połączenie z nim.
pub fn spawn(dir: &Path, args: &[String], key: Option<&[u8; 32]>) -> io::Result<Transport> {
    let ((ours, theirs), (broker, their_broker)) = (duplex_pipe()?, duplex_pipe()?);
    for h in [theirs, their_broker] { unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)?; } }
    let key = key.map(key_pipe).transpose()?;
    let mut me = HANDLE::default();
    unsafe { DuplicateHandle(GetCurrentProcess(), GetCurrentProcess(), GetCurrentProcess(), &mut me, PROCESS_DUP_HANDLE.0, true, DUPLICATE_HANDLE_OPTIONS(0))?; }
    let key_entry = key.map_or(String::new(), |k| format!(";majestic-key:handle:{}", k.0 as usize));
    // Połączenie do podpisów sesji, które otworzył Majestic. Łącznik tylko je oddaje.
    let signer = std::env::var("MAJESTIC_PODPIS").ok().and_then(|h| h.parse::<usize>().ok()).filter(|h| *h != 0).map(|h| HANDLE(h as *mut _));
    let signer_entry = signer.map_or(String::new(), |h| format!(";majestic-podpis:handle:{}", h.0 as usize));
    let entries = format!("ipc:overlapped:{};ui-handle-broker:overlapped:{};majestic-ui:handle:{}{key_entry}{signer_entry}", theirs.0 as usize, their_broker.0 as usize, me.0 as usize);
    let nul = std::fs::File::options().read(true).write(true).open("NUL")?;
    let log = unsafe { GetStdHandle(STD_ERROR_HANDLE) }.unwrap_or_default();
    let nul_h = HANDLE(nul.as_raw_handle());
    let child = crate::shield::spawn(&dir.join("ladybird-hub.exe"), args, &[("INHERITED_HANDLES", entries.into())], [nul_h, nul_h, if log.is_invalid() { nul_h } else { log }], CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
    for h in [Some(theirs), Some(their_broker), Some(me), key, signer].into_iter().flatten() { unsafe { let _ = CloseHandle(h); } }
    child?;
    if BROKER.set(BlockingChannel::new(own(broker))?).is_err() { return Err(io::Error::other("Hub już działa")); }
    Transport::new(own(ours))
}

// Pośrednik uchwytów. Biblioteka Ladybirda oczekuje tych pięciu funkcji od programu, który jej używa.
static BROKER: OnceLock<BlockingChannel> = OnceLock::new();
const PARK: u8 = 0;
const REDEEM: u8 = 1;
const FORGET: u8 = 2;
const DISCARD: u8 = 3;
const PIPE: u8 = 4;

fn ask(op: u8, token: u64, channel: u64, handles: &[(u64, u32)]) -> Option<(u64, Vec<(u64, u32)>)> {
    let mut e = Encoder::new();
    e.encode(&op).ok()?;
    e.encode(&token).ok()?;
    e.encode(&channel).ok()?;
    e.encode(&(handles.len() as u32)).ok()?;
    for (h, k) in handles { e.encode(h).ok()?; e.encode(k).ok()?; }
    // Rodzaj rury, ścieżka i rodzaj pliku: nieużywane, ale protokół ich wymaga.
    e.encode(&0u8).ok()?;
    e.encode_size(0).ok()?;
    e.encode(&0u8).ok()?;
    let r = BROKER.get()?.exchange(&e.finish().0).ok()?;
    let mut d = Decoder::new(&r, []);
    let (answered, error, token, n) = (d.decode::<u8>().ok()?, d.decode::<i32>().ok()?, d.decode::<u64>().ok()?, d.decode::<u32>().ok()?);
    if answered != op || error != 0 { return None; }
    let l = (0..n).map(|_| Some((d.decode().ok()?, d.decode().ok()?))).collect::<Option<_>>()?;
    Some((token, l))
}
fn attach((h, k): (u64, u32)) -> Option<Attachment> { Some(Attachment::from_descriptor(unsafe { OwnedDescriptor::from_raw(h as usize, DescriptorKind::from_raw(k)?) })) }

#[unsafe(no_mangle)]
unsafe extern "C" fn ipc_handle_broker_park(channel: u64, attachments: *const RawAttachment, count: usize, token: *mut u64) -> bool {
    let raw = if count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(attachments, count) } };
    // Uchwyty zostają otwarte, dopóki Hub nie potwierdzi, że ma ich kopie.
    let held: Vec<_> = unsafe { RawAttachment::take_all(raw) }.into_iter().map(Attachment::into_descriptor).collect();
    let l: Vec<_> = held.iter().map(|d| (d.as_raw() as u64, d.kind() as u32)).collect();
    ask(PARK, 0, channel, &l).map(|(t, _)| unsafe { *token = t }).is_some()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn ipc_handle_broker_redeem(token: u64, count: usize, attachments: *mut RawAttachment) -> bool {
    let Some((_, l)) = ask(REDEEM, token, 0, &[]) else { return false };
    let Some(l) = l.into_iter().map(attach).collect::<Option<Vec<_>>>() else { return false };
    if l.len() != count { return false; }
    for (i, a) in l.into_iter().enumerate() { unsafe { attachments.add(i).write(RawAttachment::from_attachment(a)); } }
    true
}
#[unsafe(no_mangle)]
extern "C" fn ipc_handle_broker_forget_channel(channel: u64) { ask(FORGET, 0, channel, &[]); }
#[unsafe(no_mangle)]
extern "C" fn ipc_handle_broker_discard(token: u64) { ask(DISCARD, token, 0, &[]); }
#[unsafe(no_mangle)]
unsafe extern "C" fn ipc_handle_broker_make_duplex_pipe(ends: *mut *mut std::ffi::c_void) -> bool {
    let Some((_, l)) = ask(PIPE, 0, 0, &[]) else { return false };
    if l.len() != 2 { return false; }
    for (i, (h, _)) in l.iter().enumerate() { unsafe { *ends.add(i) = *h as usize as *mut _; } }
    true
}
#[cfg(test)]
mod tests {
    #[test]
    fn pipe_connects_both_ends() {
        let (a, b) = super::duplex_pipe().unwrap();
        assert!(!a.is_invalid() && !b.is_invalid());
        drop((super::own(a), super::own(b)));
    }
}
