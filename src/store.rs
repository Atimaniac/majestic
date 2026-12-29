//! Pliki użytkownika: ustawienia, zakładki, historia, sesja. Wszystko w jednym folderze.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{fs, io::Write, path::{Path, PathBuf}, sync::OnceLock};

pub fn dir() -> &'static Path {
    static D: OnceLock<PathBuf> = OnceLock::new();
    D.get_or_init(|| {
        let p = std::env::var_os("MAJESTIC_DATA").map(PathBuf::from).or_else(portable).unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_else(|| ".".into())).join("Majestic")
        });
        let _ = fs::create_dir_all(&p);
        p
    })
}

/// Plik portable.txt obok programu trzyma dane w folderze dane zamiast w profilu Windows.
fn portable() -> Option<PathBuf> {
    let e = std::env::current_exe().ok()?;
    let d = e.parent()?;
    d.join("portable.txt").exists().then(|| d.join("dane"))
}
/// Silnik zakłada w folderze danych gniazdo, a Windows przyjmuje dla niego najwyżej 107 bajtów ścieżki.
const LONGEST: usize = 107 - r"\ladybird\runtime\Ladybird.socket".len();
/// Dlaczego nie da się tu trzymać danych.
pub fn problem(d: &Path) -> Option<String> {
    let n = d.to_string_lossy().len();
    if n > LONGEST { return Some(format!("Folder Majestic ma za długą ścieżkę (o {} znaków). Przenieś go bliżej początku dysku, na przykład do C:\\Majestic.", n - LONGEST)); }
    let t = d.join("zapis.tmp");
    let ok = fs::write(&t, b"").is_ok();
    let _ = fs::remove_file(&t);
    (!ok).then(|| format!("Nie mogę zapisywać w folderze {}. Przenieś Majestic tam, gdzie masz prawo zapisu.", d.display()))
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub tint: i32,
    pub search: i32,
    pub ads: bool,
    pub cookies: bool,
    pub gpu: bool,
    pub sleep: i32,
    pub restore: bool,
    pub dark: bool,
    pub bar: bool,
    pub shield_off: Vec<String>,
    pub blocked_total: u64,
}
impl Default for Settings {
    fn default() -> Self {
        Self { tint: 0, search: 0, ads: true, cookies: true, gpu: true, sleep: 1, restore: true, dark: true, bar: true, shield_off: vec![], blocked_total: 0 }
    }
}
impl Settings {
    pub fn sleep_secs(&self) -> Option<u64> {
        [Some(60), Some(300), Some(900), None].get(self.sleep as usize).copied().flatten()
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
    /// Pusty oznacza, że zakładka leży wprost na pasku.
    #[serde(default)]
    pub folder: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Visit { pub title: String, pub url: String, pub time: i64 }

pub fn default_bookmarks() -> Vec<Bookmark> {
    [("YouTube", "https://www.youtube.com/"), ("Google", "https://www.google.com/"), ("Gmail", "https://mail.google.com/"),
     ("GitHub", "https://github.com/"), ("Steam", "https://store.steampowered.com/"), ("Discord", "https://discord.com/app"),
     ("Wikipedia", "https://pl.wikipedia.org/"), ("Mapy", "https://www.google.com/maps")]
        .iter().map(|(t, u)| Bookmark { title: t.to_string(), url: u.to_string(), folder: String::new() }).collect()
}

/// Uszkodzony plik zostaje odłożony na bok, a nie nadpisany pustym.
pub fn load<T: DeserializeOwned>(name: &str) -> Option<T> {
    let p = dir().join(name);
    let b = fs::read(&p).ok()?;
    match serde_json::from_slice(&b) {
        Ok(v) => Some(v),
        Err(_) => { let _ = fs::rename(&p, p.with_extension("uszkodzony")); None }
    }
}
pub fn save<T: Serialize>(name: &str, v: &T) {
    if let Ok(b) = serde_json::to_vec_pretty(v) { let _ = write(&dir().join(name), &b); }
}
/// Zapis przez plik tymczasowy, żeby przerwany zapis nie zniszczył danych.
pub fn write(p: &Path, b: &[u8]) -> std::io::Result<()> {
    if let Some(d) = p.parent() { fs::create_dir_all(d)?; }
    let t = p.with_extension("tmp");
    let mut f = fs::File::create(&t)?;
    f.write_all(b)?;
    f.sync_all()?;
    drop(f);
    fs::rename(&t, p)
}
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
#[test]
fn data_folder() {
    let d = std::env::temp_dir().join("mj-dane");
    let _ = fs::create_dir_all(&d);
    // Ścieżka tymczasowa bywa długa, więc sprawdzamy tylko powód.
    assert!(problem(&d).is_none_or(|p| p.contains("za długą")));
    assert!(problem(Path::new(&format!("C:\\{}", "a".repeat(LONGEST)))).is_some_and(|p| p.contains("za długą")));
    assert!(problem(Path::new("Q:\\brak")).is_some_and(|p| p.contains("zapisywać")));
}
