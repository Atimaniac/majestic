//! Zamknięcie procesu przed innymi programami tego samego użytkownika: mogą go zakończyć i zapytać o stan, ale nie czytać
//! jego pamięci. Program z prawami administratora nadal może wszystko. Tego pliku używa też łącznik (silnik).
use windows::{Win32::{Foundation::*, Security::{*, Authorization::*}, System::{Diagnostics::ToolHelp::*, Threading::*}}, core::{HSTRING, PWSTR}};
use std::{ffi::{OsString, c_void}, io, os::windows::{ffi::OsStrExt, io::{FromRawHandle, OwnedHandle}}, path::Path, sync::{OnceLock, atomic::{AtomicUsize, Ordering::{Acquire, Release}}}};

/// SYNCHRONIZE, PROCESS_QUERY_LIMITED_INFORMATION i PROCESS_TERMINATE.
const ALLOWED: u32 = 0x101001;

pub fn user_of(token: HANDLE) -> windows::core::Result<String> {
    unsafe {
        // Bufor z u64, bo struktura zaczyna się od wskaźnika.
        let (mut b, mut n) = ([0u64; 32], 0);
        GetTokenInformation(token, TokenUser, Some(b.as_mut_ptr() as *mut _), size_of_val(&b) as u32, &mut n)?;
        let mut s = PWSTR::null();
        ConvertSidToStringSidW((*(b.as_ptr() as *const TOKEN_USER)).User.Sid, &mut s)?;
        let text = s.to_string().unwrap_or_default();
        LocalFree(Some(HLOCAL(s.0 as *mut _)));
        Ok(text)
    }
}
fn user() -> windows::core::Result<String> {
    unsafe {
        let mut t = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t)?;
        let r = user_of(t);
        let _ = CloseHandle(t);
        r
    }
}
/// Lista praw procesu albo wątku. OW odbiera właścicielowi prawo jej zmiany.
pub fn rules(user: &str) -> String { format!("D:P(A;;{ALLOWED:#x};;;OW)(A;;{ALLOWED:#x};;;{user})(A;;0x1fffff;;;SY)(A;;0x1fffff;;;BA)") }
/// Opis ochrony zostaje w pamięci do końca programu, bo potrzebuje go każdy nowy wątek.
fn descriptor() -> windows::core::Result<PSECURITY_DESCRIPTOR> {
    static D: OnceLock<usize> = OnceLock::new();
    if let Some(d) = D.get() { return Ok(PSECURITY_DESCRIPTOR(*d as *mut _)); }
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(rules(&user()?)), SDDL_REVISION_1, &mut sd, None)?; }
    let _ = D.set(sd.0 as usize);
    READY.store(sd.0 as usize, Release);
    Ok(sd)
}
pub fn close(process: HANDLE) -> windows::core::Result<()> { unsafe { SetKernelObjectSecurity(process, DACL_SECURITY_INFORMATION, descriptor()?) } }
/// Uruchamia program zamknięty od pierwszej chwili. Biblioteka standardowa nie umie podać listy praw przy starcie,
/// a zamknięcie dopiero po nim zostawia moment, w którym inny program zdąży otworzyć proces.
#[allow(dead_code)]
pub fn spawn(exe: &Path, args: &[String], env: &[(&str, OsString)], io: [HANDLE; 3], flags: PROCESS_CREATION_FLAGS) -> io::Result<OwnedHandle> {
    let mut line: Vec<u16> = std::iter::once(quoted(&exe.to_string_lossy())).chain(args.iter().map(|a| quoted(a))).collect::<Vec<_>>().join(" ").encode_utf16().chain([0]).collect();
    let new = |k: &OsString| env.iter().any(|(n, _)| k.eq_ignore_ascii_case(n));
    let mut all: Vec<_> = std::env::vars_os().filter(|(k, _)| !new(k)).chain(env.iter().map(|(k, v)| (k.into(), v.clone()))).collect();
    all.sort_by_key(|(k, _)| k.to_ascii_uppercase());
    let mut block: Vec<u16> = vec![];
    for (k, v) in &all { block.extend(k.encode_wide().chain(['=' as u16]).chain(v.encode_wide()).chain([0])); }
    block.push(0);
    let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor()?.0, bInheritHandle: false.into() };
    let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, dwFlags: STARTF_USESTDHANDLES, hStdInput: io[0], hStdOutput: io[1], hStdError: io[2], ..Default::default() };
    let mut pi = PROCESS_INFORMATION::default();
    unsafe {
        for h in io.iter().filter(|h| !h.is_invalid()) { SetHandleInformation(*h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)?; }
        let r = CreateProcessW(&HSTRING::from(exe), Some(PWSTR(line.as_mut_ptr())), Some(&sa), Some(&sa), true, flags | CREATE_UNICODE_ENVIRONMENT, Some(block.as_ptr() as *const c_void), None, &si, &mut pi);
        for h in io.iter().filter(|h| !h.is_invalid()) { let _ = SetHandleInformation(*h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)); }
        r?;
        let _ = CloseHandle(pi.hThread);
        Ok(OwnedHandle::from_raw_handle(pi.hProcess.0))
    }
}
/// Argument w cudzysłowie, tak jak odczytuje go CommandLineToArgvW.
fn quoted(a: &str) -> String {
    let (mut s, mut slashes) = (String::from("\""), 0);
    for c in a.chars() {
        if c == '"' { s.push_str(&"\\".repeat(slashes + 1)); }
        slashes = if c == '\\' { slashes + 1 } else { 0 };
        s.push(c);
    }
    s + &"\\".repeat(slashes) + "\""
}
pub fn close_self() {
    let r = close(unsafe { GetCurrentProcess() }).and_then(|_| close(unsafe { GetCurrentThread() })).and_then(|_| close_threads());
    if let Err(e) = r { eprintln!("Majestic: ochrona pamięci nie działa: {e}"); }
}
/// Wątki, które biblioteki uruchomiły wcześniej.
fn close_threads() -> windows::core::Result<()> {
    unsafe {
        let s = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?;
        let mut t = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut more = Thread32First(s, &mut t).is_ok();
        while more {
            // WRITE_DAC. Wątek, który już się zamknął, odmawia.
            if t.th32OwnerProcessID == GetCurrentProcessId() && let Ok(h) = OpenThread(THREAD_ACCESS_RIGHTS(0x40000), false, t.th32ThreadID) {
                let _ = close(h);
                let _ = CloseHandle(h);
            }
            more = Thread32Next(s, &mut t).is_ok();
        }
        let _ = CloseHandle(s);
    }
    Ok(())
}
static READY: AtomicUsize = AtomicUsize::new(0);
/// Windows woła to na początku każdego nowego wątku. Wątek ma własną listę praw, a kto nim steruje, steruje programem.
unsafe extern "system" fn thread(_: *mut c_void, reason: u32, _: *mut c_void) {
    const DLL_THREAD_ATTACH: u32 = 2;
    let d = READY.load(Acquire);
    if reason == DLL_THREAD_ATTACH && d != 0 { unsafe { let _ = SetKernelObjectSecurity(GetCurrentThread(), DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR(d as *mut _)); } }
}
#[used]
#[unsafe(link_section = ".CRT$XLM")]
static ON_THREAD: unsafe extern "system" fn(*mut c_void, u32, *mut c_void) = thread;

#[cfg(test)]
#[test]
fn others_cannot_read_memory() {
    use std::os::windows::{io::AsRawHandle, process::CommandExt};
    let mut c = std::process::Command::new("ping.exe").args(["-n", "20", "127.0.0.1"]).stdout(std::process::Stdio::null()).creation_flags(0x0800_0000).spawn().unwrap();
    let open = |r| unsafe { OpenProcess(r, false, c.id()).map(|h| { let _ = CloseHandle(h); }) };
    let before = open(PROCESS_VM_READ).is_ok();
    close(HANDLE(c.as_raw_handle())).unwrap();
    let r = [PROCESS_VM_READ, PROCESS_VM_WRITE, PROCESS_DUP_HANDLE, PROCESS_CREATE_THREAD, PROCESS_ACCESS_RIGHTS(0x40000)].map(|r| open(r).is_ok());
    let (limited, end) = (open(PROCESS_QUERY_LIMITED_INFORMATION).is_ok(), open(PROCESS_TERMINATE).is_ok());
    let admin = unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() };
    let _ = c.kill();
    let _ = c.wait();
    assert!(before && limited && end);
    assert!(admin || r == [false; 5], "{r:?}");
}
#[cfg(test)]
#[test]
fn new_threads_are_closed() {
    use std::os::windows::io::AsRawHandle;
    descriptor().unwrap();
    let open = |id| unsafe { OpenThread(THREAD_SET_CONTEXT, false, id).map(|h| { let _ = CloseHandle(h); }).is_ok() };
    let (tx, rx) = std::sync::mpsc::channel();
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let t = std::thread::spawn(move || { tx.send(unsafe { GetCurrentThreadId() }).unwrap(); let _ = wait.recv(); });
    let id = rx.recv().unwrap();
    let ok = open(id);
    drop(done);
    t.join().unwrap();
    // Nowy proces dostaje argumenty, środowisko i wyjście, a mimo to jest zamknięty.
    let (mut r, w) = std::io::pipe().unwrap();
    let cmd = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
    let p = spawn(&cmd, &["/d".into(), "/c".into(), "echo %MJ_PROBA%& pause".into()], &[("MJ_PROBA", "ąę 1".into())], [HANDLE(-1 as _), HANDLE(w.as_raw_handle()), HANDLE(w.as_raw_handle())], CREATE_NO_WINDOW).unwrap();
    drop(w);
    let h = HANDLE(p.as_raw_handle());
    let born = unsafe { OpenProcess(PROCESS_VM_READ, false, GetProcessId(h)).map(|h| { let _ = CloseHandle(h); }).is_ok() };
    let mut out = [0; 3];
    std::io::Read::read_exact(&mut r, &mut out).unwrap();
    unsafe { let _ = TerminateProcess(h, 0); }
    assert!(out != [0; 3]);
    assert_eq!([quoted(r"a b\"), quoted(r#"a\"b"#), quoted("")], [r#""a b\\""#, r#""a\\\"b""#, r#""""#]);
    assert!(unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() } || !born);
    assert!(unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() } || !ok);
}
