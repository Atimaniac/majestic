//! Strażnik Majestic: usługa Windows na koncie SYSTEM. Uruchamia okno Majestic w sesji użytkownika, zamknięte od pierwszej
//! chwili przed innymi programami, i tylko jemu oddaje klucz do danych. Programy działające na koncie użytkownika
//! nie mogą więc ani odczytać klucza, ani podszyć się pod Majestic.
#![windows_subsystem = "windows"]
#[path = "../cipher.rs"] mod cipher;
#[allow(dead_code)] #[path = "../guard.rs"] mod guard;
#[allow(dead_code)] #[path = "../shield.rs"] mod shield;
use cipher::Key;
use guard::{Config, Rights};
use std::{collections::BTreeMap, ffi::c_void, fs::File, os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle}, path::Path, sync::{Mutex, OnceLock, atomic::{AtomicUsize, Ordering::Relaxed}}};
use windows::{Win32::{Foundation::*, Security::{*, Authorization::*}, Storage::FileSystem::*, System::{Diagnostics::ToolHelp::*, Environment::*, Pipes::*, Registry::*, Services::*, Threading::*}, UI::WindowsAndMessaging::*}, core::{HSTRING, PCWSTR, PWSTR}};
use zeroize::Zeroizing;

type Res<T> = Result<T, String>;
fn say(what: &str) -> impl Fn(windows::core::Error) -> String + '_ { move |e| format!("{what}: {}", e.message()) }

/// Okna, które uruchomił strażnik. Otwarty uchwyt nie pozwala Windows użyć tego samego numeru drugi raz.
struct Window { pid: u32, process: OwnedHandle, user: String }
static WINDOWS: Mutex<Vec<Window>> = Mutex::new(vec![]);
fn user_of(pid: u32) -> Option<String> {
    let mut l = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    l.retain(|w| unsafe { WaitForSingleObject(HANDLE(w.process.as_raw_handle()), 0) } == WAIT_TIMEOUT);
    l.iter().find(|w| w.pid == pid).map(|w| w.user.clone())
}

/// Klucze użytkownika. Leżą w rejestrze zamknięte kluczem konta SYSTEM, więc odczyta je tylko ta usługa i administrator.
fn keys(c: &Config, user: &str) -> Res<(Key, Key)> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock();
    let (path, name) = (HSTRING::from(format!(r"SOFTWARE\Majestic\{}", c.name)), HSTRING::from(user));
    // Inne programy nie zobaczą nawet zaszyfrowanego klucza.
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(windows::core::w!("D:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)"), SDDL_REVISION_1, &mut sd, None).map_err(say("Opis klucza"))?;
        let mut k = HKEY::default();
        let r = RegCreateKeyExW(HKEY_LOCAL_MACHINE, &path, None, None, REG_OPTION_NON_VOLATILE, KEY_ALL_ACCESS, None, &mut k, None).ok()
            .and_then(|_| { let r = RegSetKeySecurity(k, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, sd).ok(); let _ = RegCloseKey(k); r });
        LocalFree(Some(HLOCAL(sd.0)));
        r.map_err(say("Nie mogę zamknąć miejsca na klucz"))?;
    }
    let mut b = vec![0u8; 4096];
    let mut n = b.len() as u32;
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &path, &name, RRF_RT_REG_BINARY, None, Some(b.as_mut_ptr() as *mut c_void), Some(&mut n)) };
    let d = if r == ERROR_FILE_NOT_FOUND {
        let d = Zeroizing::new(cipher::random::<64>().to_vec());
        let s = cipher::dpapi(&d, true).ok_or("Windows nie zaszyfrował klucza.")?;
        unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, &path, &name, REG_BINARY.0, Some(s.as_ptr() as *const c_void), s.len() as u32) }.ok().map_err(say("Nie mogę zapisać klucza"))?;
        d
    } else {
        r.ok().map_err(say("Nie mogę odczytać klucza"))?;
        // Klucza, którego nie da się otworzyć, nie wolno zastąpić nowym: przepadłby sejf.
        cipher::dpapi(&b[..n as usize], false).map(Zeroizing::new).ok_or("Windows nie otworzył klucza strażnika.")?
    };
    let half = |r: std::ops::Range<usize>| d.get(r).and_then(|b| b.try_into().ok()).map(Zeroizing::new).ok_or("Uszkodzony klucz strażnika.");
    Ok((half(0..32)?, half(32..64)?))
}

/// Tylko te zmienne okno dostaje od użytkownika. Inne potrafią na przykład podmienić biblioteki albo zapisać klucze połączeń.
const PASSED: [&str; 27] = ["ALLUSERSPROFILE", "APPDATA", "COMMONPROGRAMFILES", "COMMONPROGRAMFILES(X86)", "COMMONPROGRAMW6432", "COMPUTERNAME", "COMSPEC", "DRIVERDATA", "HOMEDRIVE", "HOMEPATH", "LOCALAPPDATA", "NUMBER_OF_PROCESSORS", "OS", "PROCESSOR_ARCHITECTURE", "PROCESSOR_IDENTIFIER", "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMW6432", "PUBLIC", "SYSTEMDRIVE", "SYSTEMROOT", "TEMP", "TMP", "USERNAME", "USERPROFILE", "WINDIR"];
fn environment(all: BTreeMap<String, String>, own: &BTreeMap<String, String>) -> Vec<u16> {
    let mut m: BTreeMap<String, String> = all.into_iter().filter(|(k, _)| PASSED.contains(&k.to_uppercase().as_str())).map(|(k, v)| (k.to_uppercase(), v)).collect();
    if let Some(w) = m.get("SYSTEMROOT").cloned() { m.insert("PATH".into(), format!(r"{w}\System32;{w}")); }
    m.extend(own.iter().map(|(k, v)| (k.to_uppercase(), v.clone())));
    let mut b: Vec<u16> = m.iter().flat_map(|(k, v)| format!("{k}={v}\0").encode_utf16().collect::<Vec<_>>()).collect();
    b.push(0);
    b
}
unsafe fn environment_of(token: HANDLE) -> Res<BTreeMap<String, String>> {
    unsafe {
        let mut p = std::ptr::null_mut();
        CreateEnvironmentBlock(&mut p, Some(token), false).map_err(say("Nie mogę odczytać środowiska"))?;
        let mut at = p as *const u16;
        let mut m = BTreeMap::new();
        while *at != 0 {
            let s = PCWSTR(at);
            let l = s.len();
            // Zmienne, które zaczynają się od "=", pamiętają foldery dysków.
            if let Some((k, v)) = String::from_utf16_lossy(s.as_wide()).split_once('=') && !k.is_empty() { m.insert(k.into(), v.into()); }
            at = at.add(l + 1);
        }
        let _ = DestroyEnvironmentBlock(p);
        Ok(m)
    }
}
/// Wiersz polecenia. Opcji nie przyjmuje poza wznowieniem, bo prosić o start może każdy program.
fn command(exe: &Path, args: &[String]) -> Res<Vec<u16>> {
    let mut s = format!("\"{}\"", exe.display());
    for a in args {
        if (a.starts_with('-') && a != "--wznow") || a.contains(['"', '\0']) { return Err(format!("Nieznana opcja: {a}")); }
        let tail = a.len() - a.trim_end_matches('\\').len();
        s += &format!(" \"{a}{}\"", "\\".repeat(tail));
    }
    let mut w: Vec<u16> = s.encode_utf16().collect();
    if w.len() > 32_000 { return Err("Za długi adres.".into()); }
    w.push(0);
    Ok(w)
}

fn launch(c: &Config, pipe: &File, args: Vec<String>) -> Res<()> {
    let dir = guard::folder().ok_or("Brak folderu programu.")?;
    let exe = dir.join("Majestic.exe");
    let mut line = command(&exe, &args)?;
    unsafe {
        ImpersonateNamedPipeClient(HANDLE(pipe.as_raw_handle())).map_err(say("Nie wiem, kto prosi"))?;
        let mut t = HANDLE::default();
        let r = OpenThreadToken(GetCurrentThread(), TOKEN_DUPLICATE | TOKEN_QUERY, true, &mut t);
        // Wątek, który został w skórze użytkownika, nie może działać dalej.
        if RevertToSelf().is_err() { std::process::abort(); }
        r.map_err(say("Nie wiem, kto prosi"))?;
        let t = OwnedHandle::from_raw_handle(t.0);
        let mut p = HANDLE::default();
        DuplicateTokenEx(HANDLE(t.as_raw_handle()), TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut p).map_err(say("Nie mogę użyć konta użytkownika"))?;
        let token = OwnedHandle::from_raw_handle(p.0);
        let token_h = HANDLE(token.as_raw_handle());
        let user = shield::user_of(token_h).map_err(say("Nie znam użytkownika"))?;
        let env = environment(environment_of(token_h)?, &c.env);

        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(shield::rules(&user)), SDDL_REVISION_1, &mut sd, None).map_err(say("Opis ochrony"))?;
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() };
        // Bez wtyczek wstrzykiwanych przez haki, bibliotek z sieci i z plików o niskim zaufaniu; System32 ma pierwszeństwo.
        let policy: u64 = 1 << 32 | 1 << 52 | 1 << 56 | 1 << 60;
        let mut n = 0;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut n);
        let mut b = vec![0u64; n.div_ceil(8)];
        let l = LPPROC_THREAD_ATTRIBUTE_LIST(b.as_mut_ptr() as *mut c_void);
        let r = (|| {
            InitializeProcThreadAttributeList(Some(l), 1, None, &mut n)?;
            UpdateProcThreadAttribute(l, 0, PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY as usize, Some(&policy as *const u64 as *const c_void), 8, None, None)?;
            let mut desk: Vec<u16> = "winsta0\\default\0".encode_utf16().collect();
            let mut si = STARTUPINFOEXW { lpAttributeList: l, ..Default::default() };
            si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            si.StartupInfo.lpDesktop = PWSTR(desk.as_mut_ptr());
            let mut pi = PROCESS_INFORMATION::default();
            CreateProcessAsUserW(Some(token_h), &HSTRING::from(exe.as_path()), Some(PWSTR(line.as_mut_ptr())), Some(&sa), Some(&sa), false,
                CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT, Some(env.as_ptr() as *const c_void), &HSTRING::from(dir.as_path()), &si.StartupInfo, &mut pi)?;
            Ok(pi)
        })();
        DeleteProcThreadAttributeList(l);
        LocalFree(Some(HLOCAL(sd.0)));
        let pi = r.map_err(say("Windows nie uruchomił okna"))?;
        let thread = OwnedHandle::from_raw_handle(pi.hThread.0);
        WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).push(Window { pid: pi.dwProcessId, process: OwnedHandle::from_raw_handle(pi.hProcess.0), user });
        ResumeThread(HANDLE(thread.as_raw_handle()));
    }
    Ok(())
}
fn talk(c: &Config, mut f: File) {
    let mut pid = 0;
    if unsafe { GetNamedPipeClientProcessId(HANDLE(f.as_raw_handle()), &mut pid) }.is_err() { return; }
    let r = match user_of(pid).map(|u| keys(c, &u)) {
        Some(Ok((key, wrap))) => Rights { key: Some(key), wrap: Some(wrap) },
        // Nasze okno, ale bez klucza: niech się nie uruchamia w kółko.
        Some(Err(e)) => { let _ = guard::recv(&mut f).and_then(|_| guard::send(&mut f, guard::NO, &[])); let _ = guard::recv(&mut f).and_then(|_| guard::send(&mut f, guard::NO, e.as_bytes())); return; }
        None => Rights::default(),
    };
    guard::serve(&mut f, r, |f, a| launch(c, f, a));
}
/// Czeka na połączenia. Rurę może otworzyć zalogowany użytkownik, ale nie program z piaskownicy ani inny komputer.
fn listen(c: &'static Config) -> Res<()> {
    static BUSY: AtomicUsize = AtomicUsize::new(0);
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let rules = HSTRING::from(format!("O:SYD:P(A;;GA;;;SY)(A;;{:#x};;;IU)S:(ML;;NW;;;ME)", guard::PIPE_RIGHTS));
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&rules, SDDL_REVISION_1, &mut sd, None).map_err(say("Opis rury"))?;
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() };
        let mut first = FILE_FLAG_FIRST_PIPE_INSTANCE;
        loop {
            let h = CreateNamedPipeW(&guard::pipe_name(c), PIPE_ACCESS_DUPLEX | first, PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 1 << 16, 1 << 16, 0, Some(&sa));
            if h.is_invalid() { return Err(say("Nie mogę otworzyć rury")(windows::core::Error::from_thread())); }
            first = FILE_FLAGS_AND_ATTRIBUTES(0);
            let f = File::from_raw_handle(h.0);
            if let Err(e) = ConnectNamedPipe(h, None) && e.code() != ERROR_PIPE_CONNECTED.to_hresult() { continue; }
            if BUSY.fetch_add(1, Relaxed) >= 64 { BUSY.fetch_sub(1, Relaxed); continue; }
            std::thread::spawn(move || { talk(c, f); BUSY.fetch_sub(1, Relaxed); });
        }
    }
}

static CONFIG: OnceLock<Config> = OnceLock::new();
static STATUS: OnceLock<usize> = OnceLock::new();
fn status(s: SERVICE_STATUS_CURRENT_STATE, code: u32) {
    let st = SERVICE_STATUS { dwServiceType: SERVICE_WIN32_OWN_PROCESS, dwCurrentState: s, dwControlsAccepted: if s == SERVICE_RUNNING { SERVICE_ACCEPT_STOP } else { 0 }, dwWin32ExitCode: code, ..Default::default() };
    if let Some(h) = STATUS.get() { unsafe { let _ = SetServiceStatus(SERVICE_STATUS_HANDLE(*h as *mut c_void), &st); } }
}
unsafe extern "system" fn control(code: u32, _: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    if code == SERVICE_CONTROL_STOP { status(SERVICE_STOPPED, 0); std::process::exit(0); }
    if code == SERVICE_CONTROL_INTERROGATE { 0 } else { ERROR_CALL_NOT_IMPLEMENTED.0 }
}
unsafe extern "system" fn service(_: u32, _: *mut PWSTR) {
    let Some(c) = CONFIG.get() else { return };
    let Ok(h) = (unsafe { RegisterServiceCtrlHandlerExW(&HSTRING::from(&c.name), Some(control), None) }) else { return };
    let _ = STATUS.set(h.0 as usize);
    status(SERVICE_RUNNING, 0);
    let _ = listen(c);
    status(SERVICE_STOPPED, ERROR_PIPE_NOT_CONNECTED.0);
}

struct Service(SC_HANDLE);
impl Drop for Service { fn drop(&mut self) { unsafe { let _ = CloseServiceHandle(self.0); } } }
/// Wywołuje instalator, z prawami administratora.
fn install(c: &Config) -> Res<()> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    unsafe {
        let m = Service(OpenSCManagerW(None, None, SC_MANAGER_CREATE_SERVICE).map_err(say("Menedżer usług"))?);
        let (name, line) = (HSTRING::from(&c.name), HSTRING::from(format!("\"{}\"", exe.display())));
        let s = match CreateServiceW(m.0, &name, &HSTRING::from("Strażnik Majestic"), SERVICE_ALL_ACCESS, SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL, &line, None, None, None, None, None) {
            Ok(s) => Service(s),
            Err(e) if e.code() == ERROR_SERVICE_EXISTS.to_hresult() => {
                let s = Service(OpenServiceW(m.0, &name, SERVICE_ALL_ACCESS).map_err(say("Usługa"))?);
                ChangeServiceConfigW(s.0, SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL, &line, None, None, None, None, None, None).map_err(say("Zmiana usługi"))?;
                s
            }
            Err(e) => return Err(say("Nowa usługa")(e)),
        };
        let mut text: Vec<u16> = "Trzyma klucz do haseł i sesji Majestic i oddaje go tylko przeglądarce Majestic.\0".encode_utf16().collect();
        let _ = ChangeServiceConfig2W(s.0, SERVICE_CONFIG_DESCRIPTION, Some(&SERVICE_DESCRIPTIONW { lpDescription: PWSTR(text.as_mut_ptr()) } as *const _ as *const c_void));
        // Usługa zachowuje tylko te uprawnienia konta SYSTEM, których potrzebuje do uruchomienia okna.
        let mut need: Vec<u16> = "SeAssignPrimaryTokenPrivilege\0SeIncreaseQuotaPrivilege\0SeImpersonatePrivilege\0SeChangeNotifyPrivilege\0\0".encode_utf16().collect();
        ChangeServiceConfig2W(s.0, SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, Some(&SERVICE_REQUIRED_PRIVILEGES_INFOW { pmszRequiredPrivileges: PWSTR(need.as_mut_ptr()) } as *const _ as *const c_void)).map_err(say("Uprawnienia usługi"))?;
        let mut again = [SC_ACTION { Type: SC_ACTION_RESTART, Delay: 1000 }; 3];
        let _ = ChangeServiceConfig2W(s.0, SERVICE_CONFIG_FAILURE_ACTIONS, Some(&SERVICE_FAILURE_ACTIONSW { dwResetPeriod: 3600, cActions: 3, lpsaActions: again.as_mut_ptr(), ..Default::default() } as *const _ as *const c_void));
        let _ = ChangeServiceConfig2W(s.0, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, Some(&SERVICE_FAILURE_ACTIONS_FLAG { fFailureActionsOnNonCrashFailures: true.into() } as *const _ as *const c_void));
        match StartServiceW(s.0, None) { Err(e) if e.code() != ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Err(say("Start usługi")(e)), _ => Ok(()) }
    }
}
/// Zamyka Majestic z tego folderu. Instalator sam tego nie umie, bo procesy są przed nim zamknięte.
fn close_windows() {
    let Some(dir) = guard::folder().map(|d| format!(r"{}\", d.display()).to_lowercase()) else { return };
    let running = || unsafe {
        let mut l: Vec<(u32, OwnedHandle)> = vec![];
        let Ok(s) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return l };
        let s = OwnedHandle::from_raw_handle(s.0);
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(HANDLE(s.as_raw_handle()), &mut e).is_ok();
        while more {
            if e.th32ProcessID != std::process::id() && let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, e.th32ProcessID) {
                let h = OwnedHandle::from_raw_handle(h.0);
                let (mut b, mut n) = ([0u16; 1024], 1024);
                if QueryFullProcessImageNameW(HANDLE(h.as_raw_handle()), PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n).is_ok() {
                    let p = String::from_utf16_lossy(&b[..n as usize]).to_lowercase();
                    if let Some(p) = p.strip_prefix(&dir) && (p == "majestic.exe" || p.starts_with(r"silnik\")) { l.push((e.th32ProcessID, h)); }
                }
            }
            more = Process32NextW(HANDLE(s.as_raw_handle()), &mut e).is_ok();
        }
        l
    };
    unsafe extern "system" fn ask(w: HWND, l: LPARAM) -> windows::core::BOOL {
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(w, Some(&mut pid));
            if (*(l.0 as *const Vec<(u32, OwnedHandle)>)).iter().any(|p| p.0 == pid) && IsWindowVisible(w).as_bool() { let _ = PostMessageW(Some(w), WM_CLOSE, WPARAM(0), LPARAM(0)); }
        }
        true.into()
    }
    let l = running();
    unsafe { let _ = EnumWindows(Some(ask), LPARAM(&l as *const _ as isize)); }
    for _ in 0..80 { if running().is_empty() { return; } std::thread::sleep(std::time::Duration::from_millis(100)); }
    for (_, h) in running() { unsafe { let h = HANDLE(h.as_raw_handle()); let _ = TerminateProcess(h, 1); WaitForSingleObject(h, 3000); } }
}
/// Zatrzymuje usługę (przed podmianą plików), a na życzenie też ją usuwa. Klucze zostają w rejestrze, bo bez nich przepadłby sejf.
fn stop(c: &Config, remove: bool) -> Res<()> {
    unsafe {
        let m = Service(OpenSCManagerW(None, None, SC_MANAGER_CONNECT).map_err(say("Menedżer usług"))?);
        let s = match OpenServiceW(m.0, &HSTRING::from(&c.name), SERVICE_STOP | SERVICE_QUERY_STATUS | 0x10000) {
            Ok(s) => Service(s),
            Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => { close_windows(); return Ok(()) }
            Err(e) => return Err(say("Usługa")(e)),
        };
        let mut st = SERVICE_STATUS::default();
        let _ = ControlService(s.0, SERVICE_CONTROL_STOP, &mut st);
        for _ in 0..100 {
            if QueryServiceStatus(s.0, &mut st).is_err() || st.dwCurrentState == SERVICE_STOPPED { break; }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        close_windows();
        if remove { DeleteService(s.0).map_err(say("Usunięcie usługi"))?; }
        Ok(())
    }
}

fn main() {
    let r = match guard::config().unwrap_or(Err("Brak pliku straznik.json.".into())) {
        Err(e) => Err(e),
        Ok(c) => match std::env::args().nth(1).as_deref() {
            Some("instaluj") => install(&c),
            Some("zatrzymaj") => stop(&c, false),
            Some("usun") => stop(&c, true),
            Some(_) => Err("Polecenia: instaluj, zatrzymaj, usun.".into()),
            None => {
                let mut name: Vec<u16> = c.name.encode_utf16().chain([0]).collect();
                let _ = CONFIG.set(c);
                let t = [SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(service) }, SERVICE_TABLE_ENTRYW::default()];
                unsafe { StartServiceCtrlDispatcherW(t.as_ptr()) }.map_err(say("To jest usługa Windows"))
            }
        },
    };
    if let Err(e) = r { eprintln!("{e}"); std::process::exit(1); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_options() {
        let p = Path::new(r"C:\a b\Majestic.exe");
        let ok = |a: &[&str]| command(p, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>()).map(|w| String::from_utf16_lossy(&w[..w.len() - 1]));
        assert_eq!(ok(&["https://a.pl/?q=1 2", "--wznow", r"C:\x\"]).unwrap(), r#""C:\a b\Majestic.exe" "https://a.pl/?q=1 2" "--wznow" "C:\x\\""#);
        assert!(ok(&["--profil=x"]).is_err() && ok(&["-x"]).is_err() && ok(&["a\" --x"]).is_err());
    }
    #[test]
    fn environment_is_clean() {
        let m = |l: &[(&str, &str)]| l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<BTreeMap<_, _>>();
        let b = environment(m(&[("SystemRoot", r"C:\Windows"), ("Path", r"C:\zle"), ("SSLKEYLOGFILE", "x"), ("MAJESTIC_SILNIK_EXE", "zly.exe"), ("Temp", "t")]), &m(&[("MAJESTIC_DATA", "d")]));
        assert_eq!(String::from_utf16_lossy(&b), "MAJESTIC_DATA=d\0PATH=C:\\Windows\\System32;C:\\Windows\0SYSTEMROOT=C:\\Windows\0TEMP=t\0\0");
    }
    #[test]
    fn strangers_are_unknown() { assert!(user_of(std::process::id()).is_none()); }
}
