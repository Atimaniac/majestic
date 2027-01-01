//! Czyta protokół Huba z plików .ipc Ladybirda: nadaje numery wiadomościom i sprawdza, czy te, których używamy,
//! nadal wyglądają tak jak w protokol.txt. Zmiana w Ladybirdzie zatrzymuje budowanie, zamiast psuć program w trakcie.
use std::{env, fmt::Write, fs, path::Path};

/// Treść bez komentarzy i zbędnych odstępów.
fn clean(t: &str) -> String {
    t.lines().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ")
}
/// Odpowiednik AK::string_hash.
fn hash(s: &str) -> u32 {
    let mut h = s.bytes().fold(0u32, |h, b| { let h = h.wrapping_add(b as u32); let h = h.wrapping_add(h << 10); h ^ (h >> 6) });
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}
fn endpoint(out: &mut String, module: &str, name: &str, text: &str) {
    let body = text.split_once(&format!("endpoint {name} {{")).expect("brak punktu końcowego").1;
    let body = body.rsplit_once('}').expect("brak końca").0;
    writeln!(out, "#[allow(dead_code)] pub mod {module} {{ pub const MAGIC: u32 = {};", hash(name)).unwrap();
    let (mut rest, mut id) = (body.trim(), 0);
    while !rest.is_empty() {
        let (head, tail) = rest.split_once('(').expect("wiadomość");
        let arrow = tail.find(") =").expect("strzałka");
        id += 1;
        writeln!(out, "pub const {}: i32 = {id};", head.trim().to_uppercase()).unwrap();
        let after = &tail[arrow + 3..];
        // Wiadomość z odpowiedzią zajmuje dwa numery: drugi ma odpowiedź.
        rest = if let Some(r) = after.strip_prefix("> ").map(|r| r.trim_start_matches("async ").trim_start_matches("deferred ")).and_then(|r| r.strip_prefix('(')) { id += 1; r.split_once(')').expect("odpowiedź").1 } else { after.strip_prefix('|').expect("koniec wiadomości") }.trim();
    }
    out.push_str("}\n");
}
fn main() {
    println!("cargo:rerun-if-env-changed=LADYBIRD");
    println!("cargo:rerun-if-changed=protokol.txt");
    let root = env::var("LADYBIRD").expect("Ustaw LADYBIRD na folder ze źródłami Ladybirda (robi to „narzedzia silnik”).");
    let read = |p: &str| {
        let p = Path::new(&root).join(p);
        println!("cargo:rerun-if-changed={}", p.display());
        clean(&fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
    };
    let (client, server) = (read("Services/Hub/HubClient.ipc"), read("Services/Hub/HubServer.ipc"));
    let mut text = String::new();
    for l in fs::read_to_string("protokol.txt").expect("protokol.txt").lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        match l.strip_prefix('@') {
            Some(p) => text = read(p),
            None => assert!(text.contains(l), "Protokół Huba zmienił się, popraw łącznik i protokol.txt: {l}"),
        }
    }
    let mut out = String::new();
    endpoint(&mut out, "client", "HubClient", &client);
    endpoint(&mut out, "server", "HubServer", &server);
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("protocol.rs"), out).unwrap();
}
