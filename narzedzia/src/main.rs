//! Budowanie łącznika i pakowanie Majestic. Uruchamiaj z folderu repozytorium: cargo run --manifest-path narzedzia/Cargo.toml -- <polecenie>
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet}, error::Error, fs, io::{Read, Write}, path::{Path, PathBuf}, process::Command};

type Res<T> = Result<T, Box<dyn Error>>;
const HELP: &str = "Polecenia:
  silnik <źródła Ladybirda> <folder silnik>              buduje łącznik majestic-silnik.exe i kładzie go w <folder silnik>/bin
  zbierz <Build/release Ladybirda> <folder silnik>       kopiuje potrzebne pliki silnika
  portable <Majestic.exe> <folder silnik> <folder Microsoft.VC143.CRT> <źródła Ladybirda> <plik zip>
  program <Majestic.exe> <majestic-straznik.exe> <folder silnik> <folder Microsoft.VC143.CRT> <źródła Ladybirda> <pusty folder>   pliki dla instalator.iss";
const SERVICES: [&str; 12] = ["hub", "probe", "gpu", "net", "render", "image", "media", "video", "audio", "camera", "webrtc", "screen"];
const RUNTIME: [&str; 4] = ["msvcp140.dll", "msvcp140_atomic_wait.dll", "vcruntime140.dll", "vcruntime140_1.dll"];

fn repo() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("repozytorium").into() }
fn cargo() -> Command { Command::new(std::env::var("CARGO").unwrap_or("cargo".into())) }
/// Cargo dla łącznika, który bierze biblioteki komunikacji ze wskazanych źródeł Ladybirda.
fn bridge(what: &str, ladybird: &Path) -> Res<Command> {
    let root = std::path::absolute(ladybird)?.to_string_lossy().replace('\\', "/");
    let mut c = cargo();
    c.arg(what).current_dir(repo().join("silnik")).env("LADYBIRD", &root);
    for (n, p) in [("libipc_rust", "LibIPC"), ("libcore_rust", "LibCore")] { c.arg("--config").arg(format!("patch.crates-io.{n}.path='{root}/Libraries/{p}/Rust'")); }
    Ok(c)
}
fn build_bridge(ladybird: &Path, to: &Path) -> Res<()> {
    let target = std::path::absolute(std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| repo().join("target"), PathBuf::from))?.join("silnik");
    let mut c = bridge("build", ladybird)?;
    // Biblioteka C w środku, więc łącznik nie potrzebuje dodatkowych plików. Ścieżki z tego komputera nie trafiają do programu.
    let mut flags = vec!["-Ctarget-feature=+crt-static".to_string()];
    for (dir, name) in [(std::env::var("USERPROFILE").unwrap_or_default(), "~"), (repo().to_string_lossy().into(), "majestic")] { if !dir.is_empty() { flags.push(format!("--remap-path-prefix={dir}={name}")); } }
    c.args(["--release", "--locked"]).env("CARGO_TARGET_DIR", &target).env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));
    if !c.status()?.success() { return Err("Łącznik się nie zbudował.".into()); }
    fs::create_dir_all(to.join("bin"))?;
    let exe = to.join("bin/majestic-silnik.exe");
    fs::copy(target.join("release/majestic-silnik.exe"), &exe)?;
    println!("{}", exe.display());
    Ok(())
}

/// Biblioteki, których plik potrzebuje na starcie albo ładuje później.
fn imports(p: &Path) -> Res<Vec<String>> {
    let data = fs::read(p)?;
    let pe = object::read::pe::PeFile64::parse(&*data)?;
    let name = |b: &[u8]| String::from_utf8_lossy(b).to_lowercase();
    let mut l = vec![];
    if let Some(t) = pe.import_table()? {
        let mut i = t.descriptors()?;
        while let Some(d) = i.next()? { l.push(name(t.name(d.name.get(object::LittleEndian))?)); }
    }
    if let Some(t) = pe.data_directories().delay_load_import_table(&*data, &pe.section_table())? {
        let mut i = t.descriptors()?;
        while let Some(d) = i.next()? { l.push(name(t.name(d.dll_name_rva.get(object::LittleEndian))?)); }
    }
    Ok(l)
}
fn files(dir: &Path) -> Res<Vec<PathBuf>> {
    let (mut todo, mut out) = (vec![dir.to_path_buf()], vec![]);
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(&d)? { let e = e?; if e.file_type()?.is_dir() { todo.push(e.path()) } else { out.push(e.path()) } }
    }
    out.sort();
    Ok(out)
}
fn collect(from: &Path, to: &Path) -> Res<()> {
    let mut have = BTreeMap::new();
    for e in fs::read_dir(from.join("bin"))? { let e = e?; if e.file_type()?.is_file() { have.insert(e.file_name().to_string_lossy().to_lowercase(), e.path()); } }
    let mut todo: Vec<String> = SERVICES.iter().map(|n| format!("ladybird-{n}.exe")).collect();
    if let Some(n) = todo.iter().find(|n| !have.contains_key(*n)) { return Err(format!("W budowie Ladybirda brakuje {n}.").into()); }
    let mut done = BTreeSet::new();
    while let Some(n) = todo.pop() {
        if let Some(p) = have.get(&n) && done.insert(n) { todo.extend(imports(p)?); }
    }
    fs::create_dir_all(to.join("bin"))?;
    for n in &done { fs::copy(&have[n], to.join("bin").join(have[n].file_name().expect("nazwa")))?; }
    let share = from.join("share/Lagom");
    for f in files(&share)? {
        let t = to.join("share/Lagom").join(f.strip_prefix(&share)?);
        fs::create_dir_all(t.parent().expect("folder"))?;
        fs::copy(&f, t)?;
    }
    fs::copy(from.join("LICENSES.txt"), to.join("LICENCJE.txt"))?;
    let size: u64 = files(to)?.iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
    println!("{} plików programu, razem {} MB", done.len(), size >> 20);
    println!("nieużyte: {}", have.keys().filter(|n| n.ends_with(".dll") && !done.contains(*n) && !n.starts_with("qt")).cloned().collect::<Vec<_>>().join(", "));
    Ok(())
}

fn is_licence(f: &Path) -> bool {
    let name = f.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let text = f.extension().is_none_or(|e| ["md", "txt"].iter().any(|x| e.eq_ignore_ascii_case(x)));
    text && ["license", "licence", "copying", "notice", "copyright", "unlicense"].iter().any(|p| name.starts_with(p)) || f.parent().is_some_and(|p| p.ends_with("LICENSES"))
}
fn hex(b: &[u8]) -> String { b.iter().map(|b| format!("{b:02x}")).collect() }
/// Treść licencji bibliotek Rust wbudowanych w Majestic.exe i łącznik.
fn licences(ladybird: &Path) -> Res<String> {
    let mut main = cargo();
    main.arg("metadata").current_dir(repo());
    let mut packages = BTreeMap::new();
    for mut c in [main, bridge("metadata", ladybird)?] {
        let o = c.args(["--format-version", "1", "--locked", "--filter-platform", "x86_64-pc-windows-msvc"]).output()?;
        if !o.status.success() { return Err(String::from_utf8_lossy(&o.stderr).into()); }
        let m: serde_json::Value = serde_json::from_slice(&o.stdout)?;
        for p in m["packages"].as_array().ok_or("cargo metadata")? {
            // Pakiety bez źródła to nasz kod i części Ladybirda, który ma własny plik licencji.
            if !p["source"].is_null() { packages.insert((p["name"].as_str().unwrap_or("").to_string(), p["version"].as_str().unwrap_or("").to_string()), p.clone()); }
        }
    }
    let mut texts: BTreeMap<String, (String, BTreeSet<String>)> = BTreeMap::new();
    let mut missing = vec![];
    for ((name, version), p) in &packages {
        let who = format!("{name} {version} ({})", p["license"].as_str().unwrap_or("licencja w pliku"));
        let root = Path::new(p["manifest_path"].as_str().unwrap_or("")).parent().ok_or("folder pakietu")?;
        let found: Vec<_> = files(root)?.into_iter().filter(|f| is_licence(f)).collect();
        if found.is_empty() {
            let authors: Vec<_> = p["authors"].as_array().into_iter().flatten().filter_map(|a| a.as_str()).collect();
            missing.push(format!("{who} {}; autorzy: {}", p["repository"].as_str().unwrap_or(""), if authors.is_empty() { "w repozytorium".into() } else { authors.join(", ") }));
        }
        for f in found {
            let t = String::from_utf8_lossy(&fs::read(f)?).trim().to_string();
            let key = hex(&Sha256::digest(t.split_whitespace().collect::<Vec<_>>().join(" ")));
            texts.entry(key).or_insert_with(|| (t, BTreeSet::new())).1.insert(who.clone());
        }
    }
    let (line, thin) = ("=".repeat(78), "-".repeat(78));
    let mut out = "Majestic używa poniższych bibliotek. Interfejs powstał w Slint (https://slint.dev), na licencji Royalty-free.\n\n".to_string();
    let mut l: Vec<_> = texts.into_values().collect();
    l.sort_by(|a, b| a.1.cmp(&b.1));
    for (t, users) in l { out += &format!("{line}\n{}\n{thin}\n{t}\n\n", users.into_iter().collect::<Vec<_>>().join("\n")); }
    out += &format!("{line}\nBiblioteki bez własnego pliku licencji (obowiązuje licencja w nawiasie):\n{}\n", missing.join("\n"));
    Ok(out)
}
/// Wspólna zawartość wersji portable i instalatora.
fn contents(exe: &Path, engine: &Path, crt: &Path) -> Res<BTreeMap<String, PathBuf>> {
    let mut l = BTreeMap::from([("Majestic.exe".to_string(), exe.to_path_buf()), ("README.md".into(), repo().join("README.md")), ("silnik/LICENCJA-Ladybird.txt".into(), repo().join("silnik/LICENCJA-Ladybird.txt")), ("silnik/LICENCJA-SQLite3MC.txt".into(), repo().join("silnik/LICENCJA-SQLite3MC.txt"))]);
    for f in files(engine)? { l.insert(format!("silnik/{}", f.strip_prefix(engine)?.to_string_lossy().replace('\\', "/")), f); }
    for n in RUNTIME { l.insert(format!("silnik/bin/{n}"), crt.join(n)); }
    if !l.contains_key("silnik/bin/majestic-silnik.exe") { return Err("Brak łącznika. Najpierw uruchom polecenie silnik.".into()); }
    Ok(l)
}
fn program(exe: &Path, guard: &Path, engine: &Path, crt: &Path, ladybird: &Path, out: &Path) -> Res<()> {
    let mut l = contents(exe, engine, crt)?;
    l.insert("majestic-straznik.exe".into(), guard.into());
    if out.exists() && fs::read_dir(out)?.next().is_some() { return Err("Folder na program nie jest pusty.".into()); }
    for (n, f) in &l {
        let to = out.join(n);
        fs::create_dir_all(to.parent().ok_or("folder")?)?;
        fs::copy(f, &to).map_err(|e| format!("{}: {e}", f.display()))?;
    }
    fs::write(out.join("straznik.json"), r#"{"name":"MajesticStraznik"}"#)?;
    fs::write(out.join("LICENCJE-Majestic.txt"), licences(ladybird)?)?;
    println!("{} plików", l.len() + 2);
    Ok(())
}
fn portable(exe: &Path, engine: &Path, crt: &Path, ladybird: &Path, out: &Path) -> Res<()> {
    let l = contents(exe, engine, crt)?;
    let mut z = zip::ZipWriter::new(fs::File::create(out)?);
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).compression_level(Some(9));
    for (n, f) in &l {
        z.start_file(format!("Majestic/{n}"), o)?;
        z.write_all(&fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?)?;
    }
    z.start_file("Majestic/portable.txt", o)?;
    z.write_all("Dopóki ten plik leży obok Majestic.exe, dane są w folderze dane obok programu.\r\n".as_bytes())?;
    z.start_file("Majestic/LICENCJE-Majestic.txt", o)?;
    z.write_all(licences(ladybird)?.as_bytes())?;
    z.finish()?;
    let mut b = vec![];
    fs::File::open(out)?.read_to_end(&mut b)?;
    println!("{} plików, {} MB, SHA-256 {}", l.len() + 2, b.len() >> 20, hex(&Sha256::digest(&b)));
    Ok(())
}

fn main() -> Res<()> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let (name, rest) = args.split_first().ok_or(HELP)?;
    match (name.to_str().unwrap_or(""), rest) {
        ("silnik", [ladybird, to]) => build_bridge(ladybird, to),
        ("zbierz", [from, to]) => collect(from, to),
        ("portable", [exe, engine, crt, ladybird, out]) => portable(exe, engine, crt, ladybird, out),
        ("program", [exe, guard, engine, crt, ladybird, out]) => program(exe, guard, engine, crt, ladybird, out),
        _ => Err(HELP.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn licence_files() {
        for f in ["LICENSE", "a/licence-MIT.txt", "COPYING", "Notice.md", "a/LICENSES/MIT.toml"] { assert!(is_licence(Path::new(f)), "{f}"); }
        for f in ["license.rs", "src/lib.rs", "readme.md"] { assert!(!is_licence(Path::new(f)), "{f}"); }
    }
    #[test]
    fn imports_of_this_program() { assert!(imports(&std::env::current_exe().unwrap()).unwrap().contains(&"kernel32.dll".to_string())); }
}
