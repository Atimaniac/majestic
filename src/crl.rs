//! Lista unieważnionych certyfikatów (CRLite). Mozilla układa ją z list wszystkich publicznych wystawców i wydaje co 12 godzin.
//! Majestic ją pobiera, a silnik sprawdza u siebie, więc nikt nie dowiaduje się, jaką stronę otwierasz.
use clubcard_crlite::CRLiteClubcard;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs, path::PathBuf, time::Duration};

const RECORDS: &str = "https://firefox.settings.services.mozilla.com/v1/buckets/security-state/collections/cert-revocations/records";
const FILES: &str = "https://firefox-settings-attachments.cdn.mozilla.net/";
const EVERY: Duration = Duration::from_secs(6 * 3600);
const LIMIT: u64 = 64 << 20;

/// Gotowa lista dla silnika. Osobny folder, bo jego procesy sieciowe mogą go czytać. Każda wersja to nowy plik z czasem
/// w nazwie, bo używanego Windows nie pozwala podmienić.
pub fn folder() -> PathBuf { crate::store::dir().join("uniewaznione") }
/// Filtry w postaci, w jakiej wydaje je Mozilla. Dzięki nim następnym razem wystarczy pobrać brakujące.
fn source() -> PathBuf { crate::store::dir().join("crlite.bin") }

#[derive(Deserialize)]
struct Records { data: Vec<Record> }
#[derive(Deserialize)]
struct Record { #[serde(default)] channel: String, #[serde(default)] incremental: bool, attachment: File }
#[derive(Deserialize)]
struct File { hash: String, location: String, size: u64 }

fn hex(b: &[u8]) -> String { Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect() }

/// Plik to kolejne filtry, każdy poprzedzony długością. Uszkodzony wczytuje się do miejsca uszkodzenia.
fn split(mut b: &[u8]) -> Vec<&[u8]> {
    let mut v = vec![];
    while let Some((n, r)) = b.split_first_chunk::<4>() {
        let Some((f, r)) = r.split_at_checked(u32::from_le_bytes(*n) as usize) else { break };
        v.push(f);
        b = r;
    }
    v
}
/// Pełny filtr i przyrosty. Bez pełnego lista nic nie znaczy.
fn wanted(json: &[u8]) -> Option<Vec<File>> {
    let mut v = serde_json::from_slice::<Records>(json).ok()?.data;
    v.retain(|r| r.channel == "default");
    v.sort_by_key(|r| r.incremental);
    let fine = v.first().is_some_and(|r| !r.incremental) && v.iter().map(|r| r.attachment.size).sum::<u64>() < LIMIT;
    fine.then(|| v.into_iter().map(|r| r.attachment).collect())
}

/// Pobiera tylko filtry, których jeszcze nie ma. Plik zmienia się dopiero, gdy są wszystkie i zgadzają się ich skróty.
fn update() -> Option<()> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(120))).https_only(true).build().into();
    let get = |u: &str| agent.get(u).call().ok()?.body_mut().with_config().limit(LIMIT).read_to_vec().ok();
    let want = wanted(&get(RECORDS)?)?;
    let old = fs::read(source()).unwrap_or_default();
    let old_filters: Vec<(String, &[u8])> = split(&old).into_iter().map(|f| (hex(f), f)).collect();
    if !lists().is_empty() && old_filters.iter().map(|f| &f.0).eq(want.iter().map(|f| &f.hash)) {
        // Nic nowego. Data pliku mówi, kiedy ostatnio udało się sprawdzić, więc wystarczy ją zmienić.
        return fs::File::options().write(true).open(source()).and_then(|f| f.set_modified(std::time::SystemTime::now())).ok();
    }
    let have: HashMap<String, &[u8]> = old_filters.into_iter().collect();
    let mut new = Vec::with_capacity(want.iter().map(|f| f.size as usize + 4).sum());
    for f in &want {
        let got;
        let b = match have.get(&f.hash) { Some(b) => *b, None => { got = get(&format!("{FILES}{}", f.location)).filter(|b| hex(b) == f.hash)?; &got } };
        new.extend((b.len() as u32).to_le_bytes());
        new.extend(b);
    }
    // Te listy mają po kilkadziesiąt MB, więc naraz jest w pamięci tylko to, co potrzebne.
    drop(have);
    drop(old);
    let parts = flat(&split(&new))?;
    crate::store::write_parts(&folder().join(format!("{:012}.crl", crate::store::now())), &parts.each_ref().map(|p| &p[..])).ok()?;
    drop(parts);
    // Używanej jeszcze nie da się usunąć. Zniknie następnym razem.
    for p in lists().iter().rev().skip(1) { let _ = fs::remove_file(p); }
    crate::store::write(&source(), &new).ok()
}
/// Od najstarszej.
fn lists() -> Vec<PathBuf> {
    let mut v: Vec<_> = fs::read_dir(folder()).into_iter().flatten().filter_map(|e| Some(e.ok()?.path())).filter(|p| p.extension().is_some_and(|e| e == "crl")).collect();
    v.sort();
    v
}

/// Przepisuje filtry do jednego pliku, który silnik czyta bez wczytywania (revocation_list.rs w ladybird.patch).
/// Oddaje kolejne części pliku: tablice, słowa filtrów i wyjątki.
fn flat(filters: &[&[u8]]) -> Option<[Vec<u8>; 3]> {
    let (mut periods, mut issuers, mut columns, mut exceptions) = (vec![], vec![], vec![], vec![]);
    // Słowa zajmują prawie cały filtr. Zapas mieści dopełnienie kolumn.
    let mut words: Vec<u8> = Vec::with_capacity(filters.iter().map(|f| f.len()).sum::<usize>() * 9 / 8);
    for (n, f) in filters.iter().enumerate() {
        let c = CRLiteClubcard::from_bytes(f).ok()?;
        let c = c.as_ref();
        for (log, t) in c.universe.iter() { periods.push((log.0, [n as u64, t.low.0, t.high.0])); }
        // Kolumna 0 to dokładna część filtru, a po niej są przybliżone.
        let first = columns.len() as u64;
        for w in std::iter::once(&c.exact_filter).chain(&c.approx_filter) {
            columns.push([words.len() as u64 / 8, w.len() as u64]);
            for x in w { words.extend(x.to_le_bytes()); }
        }
        for (k, e) in &c.index {
            if e.approx_filter_rank > c.approx_filter.len() { return None; }
            let at = exceptions.len();
            for x in &e.exceptions { exceptions.extend((x.len() as u32).to_le_bytes()); exceptions.extend(x); }
            let v = [e.approx_filter_m, e.approx_filter_offset, e.exact_filter_m, e.exact_filter_offset, first as usize, e.approx_filter_rank, e.inverted as usize, at, e.exceptions.len()];
            issuers.push((<[u8; 32]>::try_from(&k[..]).ok()?, n as u64, v.map(|v| v as u64)));
        }
    }
    periods.sort();
    issuers.sort();
    let mut b = b"MAJCRL01".to_vec();
    let mut put = |v: &[u64]| for x in v { b.extend(x.to_le_bytes()); };
    put(&[periods.len(), issuers.len(), columns.len(), words.len() / 8, exceptions.len()].map(|n| n as u64));
    // Klucz to pierwsze 32 bajty każdego wpisu.
    let key = |k: [u8; 32]| -> [u64; 4] { std::array::from_fn(|i| u64::from_le_bytes(k[i * 8..][..8].try_into().unwrap())) };
    for (k, v) in periods { put(&key(k)); put(&v); }
    for (k, n, v) in issuers { put(&key(k)); put(&[n]); put(&v); }
    for c in columns { put(&c); }
    Some([b, words, exceptions])
}

/// Dba w tle o świeżą listę przez cały czas działania programu.
pub fn start() {
    let _ = std::thread::Builder::new().name("uniewaznione".into()).spawn(|| loop {
        let age = fs::metadata(source()).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        let wait = match age { Some(a) if a < EVERY => EVERY - a, _ => if update().is_some() { EVERY } else { Duration::from_secs(900) } };
        std::thread::sleep(wait.max(Duration::from_secs(60)));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn records_and_file() {
        let r = |c, i, h| format!(r#"{{"channel":"{c}","incremental":{i},"attachment":{{"hash":"{h}","location":"x","size":5}}}}"#);
        let j = |v: &[String]| format!(r#"{{"data":[{}]}}"#, v.join(","));
        let w = wanted(j(&[r("default", true, "b"), r("compat", false, "c"), r("default", false, "a")]).as_bytes()).unwrap();
        assert_eq!(w.iter().map(|f| f.hash.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(wanted(j(&[r("default", true, "b")]).as_bytes()).is_none() && wanted(b"<html>").is_none());
        assert_eq!(split(&[1, 0, 0, 0, 7, 0, 0, 0, 0, 9, 0, 0, 0, 1]), [&[7u8][..], &[]]);
    }
    /// Prawdziwe pobranie, tylko na życzenie: cargo test crl -- --ignored
    #[test]
    #[ignore]
    fn downloads() {
        update().unwrap();
        let whole = flat(&split(&fs::read(source()).unwrap())).unwrap().concat();
        assert!(fs::read(lists().last().unwrap()).unwrap() == whole);
        let before = (lists(), fs::metadata(source()).unwrap().modified().unwrap());
        let t = std::time::Instant::now();
        update().unwrap();
        // Bez zmian zostaje ten sam plik, a przesuwa się tylko data sprawdzenia.
        assert!(lists() == before.0 && fs::metadata(source()).unwrap().modified().unwrap() > before.1);
        println!("{:?}, ponownie {:?}", lists().iter().map(|p| fs::metadata(p).unwrap().len()).collect::<Vec<_>>(), t.elapsed());
    }
}
