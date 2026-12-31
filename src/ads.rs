//! Blokowanie reklam: pobiera listy z katalogu Brave, a stosuje je Ladybird (ten sam adblock-rust).
use std::{fs, path::PathBuf, sync::{RwLock, atomic::{AtomicBool, AtomicI32, Ordering::Relaxed}}, time::Duration};

const UBO: &str = "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/";
const BRAVE: &str = "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-lists/";
/// Parametry śledzące, które osłona usuwa z adresów.
const LINKS: &str = "privacy-removeparam.txt";
/// (adres, tylko dla okien o ciasteczkach)
fn lists() -> Vec<(String, bool)> {
    let mut v = vec![];
    for n in ["filters", "filters-2020", "filters-2021", "filters-2022", "filters-2023", "filters-2024", "filters-2025", "filters-2026",
              "filters-general", "badware", "resource-abuse", "unbreak", "quick-fixes", "ubo-link-shorteners", "privacy"] {
        v.push((format!("{UBO}{n}.txt"), false));
    }
    v.push((format!("{UBO}{LINKS}"), false));
    v.push(("https://easylist.to/easylist/easylist.txt".into(), false));
    v.push(("https://easylist.to/easylist/easyprivacy.txt".into(), false));
    v.push(("https://raw.githubusercontent.com/brave/adblock-lists/master/brave-unbreak.txt".into(), false));
    for n in ["brave-specific", "brave-social", "brave-unbreak", "brave-sugarcoat", "brave-firstparty", "brave-firstparty-regional"] {
        v.push((format!("{BRAVE}{n}.txt"), false));
    }
    v.push(("https://raw.githubusercontent.com/MajkiIT/polish-ads-filter/master/polish-adblock-filters/adblock.txt".into(), false));
    v.push(("https://secure.fanboy.co.nz/fanboy-cookiemonster_ubo.txt".into(), true));
    v.push((format!("{UBO}annoyances-cookies.txt"), true));
    v.push((format!("{BRAVE}brave-cookie-specific.txt"), true));
    v
}

static BUSY: AtomicBool = AtomicBool::new(false);
/// 1: pobieranie, 2: gotowe, 3: brak list.
pub static STATE: AtomicI32 = AtomicI32::new(1);
static INFO: RwLock<String> = RwLock::new(String::new());

pub fn info() -> String { INFO.read().map(|s| s.clone()).unwrap_or_default() }
fn root() -> PathBuf { crate::store::dir().join("oslona") }
fn file_name(url: &str) -> String { url.trim_start_matches("https://").replace(['/', ':', '?'], "_") }

/// Po tym widać, że nowa wersja programu ma inny zestaw list i trzeba go pobrać od razu, a nie po dobie.
fn mark() -> String { format!("list: {}", lists().len()) }

/// Pobrane listy, które ma wczytać silnik.
pub fn paths(cookies: bool) -> Vec<PathBuf> {
    lists().into_iter().filter(|l| cookies || !l.1).map(|l| root().join(file_name(&l.0))).filter(|p| p.exists()).collect()
}
fn count(cookies: bool) -> usize {
    paths(cookies).iter().filter_map(|p| fs::read_to_string(p).ok()).map(|t| t.lines().filter(|l| !l.is_empty() && !l.starts_with('!')).count()).sum()
}

/// Lista parametrów w postaci, którą rozumie silnik. adblock-rust nie zna wyjątków (`@@`) dla `removeparam` i pominąłby je,
/// a wtedy czyszczenie psułoby strony, które te parametry naprawdę czytają. Dlatego każdy wyjątek trafia do samych reguł jako `to=~strona`.
/// Wyjątek dla części strony obejmuje całą stronę: lepiej zostawić parametr niż zepsuć stronę.
fn links(text: &str) -> String {
    use std::collections::{BTreeSet, HashMap};
    let rules = || text.lines().map(str::trim).filter(|l| !l.starts_with('!')).filter_map(|l| l.rsplit_once('$')).filter_map(|(p, o)| {
        let value = o.split(',').find_map(|o| if o == "removeparam" { Some("") } else { o.strip_prefix("removeparam=") })?;
        (!value.starts_with(['/', '~'])).then_some((p, o, value))
    });
    let host = |p: &str| p.strip_prefix("||").map(|h| h.split(['/', '^', '?', ':']).next().unwrap_or("").trim_end_matches('*').to_lowercase()).filter(|h| !h.is_empty());
    // Pusta nazwa oznacza wyjątek dla wszystkich parametrów.
    let (mut safe, mut never): (HashMap<&str, BTreeSet<String>>, BTreeSet<&str>) = Default::default();
    for (p, o, v) in rules().filter_map(|(p, o, v)| Some((p.strip_prefix("@@")?, o, v))) {
        let sites = host(p).map(|h| vec![h]).or_else(|| Some(o.split(',').find_map(|o| o.strip_prefix("domain="))?.split('|').filter(|d| !d.starts_with('~')).map(String::from).collect()));
        match sites { Some(s) => safe.entry(v).or_default().extend(s), None => { never.insert(v); } }
    }
    let mut out = String::from("! Lista uBlock Origin przerobiona przez Majestic: wyjątki są w regułach.\n");
    for (p, o, v) in rules().filter(|(p, _, v)| !p.starts_with("@@") && !v.is_empty() && !never.contains(v)) {
        let sites: BTreeSet<&String> = ["", v].iter().filter_map(|k| safe.get(k)).flatten().collect();
        let part = |a: &str, b: &str| a == b || a.strip_suffix(b).is_some_and(|x| x.ends_with('.'));
        if let Some(h) = host(p) {
            if sites.iter().any(|s| { let s = s.trim_end_matches('.'); part(&h, s) || part(s, &h) || h.starts_with(&format!("{s}.")) }) { continue; }
            out += &format!("{p}${o}\n");
            continue;
        }
        // „google.” to skrót na google we wszystkich krajach. Silnik chce pełnych nazw.
        let not: Vec<String> = sites.iter().flat_map(|s| if s.ends_with('.') { ["com", "pl", "de", "fr", "co.uk", "ca", "it", "es"].iter().map(|t| format!("~{s}{t}")).collect() } else { vec![format!("~{s}")] }).collect();
        let not = not.join("|");
        out += &if not.is_empty() { format!("{p}${o}\n") } else if o.contains("to=") { format!("{p}${}\n", o.replacen("to=", &format!("to={not}|"), 1)) } else { format!("{p}${o},to={not}\n") };
    }
    out
}

/// Pobiera listy równolegle. Lista, która się nie pobrała, zostaje w poprzedniej wersji.
fn download() -> usize {
    let d = root();
    let _ = fs::create_dir_all(&d);
    let urls: Vec<String> = lists().into_iter().map(|l| l.0).collect();
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(40))).https_only(true).build().into();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let ok = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| loop {
                let Some(u) = urls.get(next.fetch_add(1, Relaxed)) else { break };
                let Ok(mut r) = agent.get(u).call() else { continue };
                let Ok(b) = r.body_mut().with_config().limit(40 << 20).read_to_vec() else { continue };
                let b = if u.ends_with(LINKS) { links(&String::from_utf8_lossy(&b)).into_bytes() } else { b };
                let good = !b.starts_with(b"<") && b.len() > 20;
                if good && crate::store::write(&d.join(file_name(u)), &b).is_ok() { ok.fetch_add(1, Relaxed); }
            });
        }
    });
    if ok.load(Relaxed) > 0 { let _ = crate::store::write(&d.join("pobrano.txt"), mark().as_bytes()); }
    ok.load(Relaxed)
}

/// Dba w tle o świeże listy. `done` dostaje informację, czy pobrały się nowe.
pub fn start(cookies: bool, force: bool, done: impl Fn(bool) + Send + 'static) {
    if BUSY.swap(true, Relaxed) { return; }
    let _ = std::thread::Builder::new().name("oslona".into()).spawn(move || {
        let fresh = fs::read_to_string(root().join("pobrano.txt")).is_ok_and(|t| t == mark()) && fs::metadata(root().join("pobrano.txt")).and_then(|m| m.modified()).ok()
            .and_then(|t| t.elapsed().ok()).is_some_and(|e| e < Duration::from_secs(86_400));
        let got = if force || !fresh { download() } else { 0 };
        let n = count(cookies);
        STATE.store(if n < 1000 { 3 } else { 2 }, Relaxed);
        if let Ok(mut i) = INFO.write() { *i = if n < 1000 { "Nie udało się pobrać list. Sprawdź internet i kliknij Odśwież.".into() } else { format!("Listy gotowe: {n} reguł.") }; }
        BUSY.store(false, Relaxed);
        done(got > 0);
    });
}

#[cfg(test)]
#[test]
fn list_names() {
    let l = lists();
    let names: std::collections::HashSet<String> = l.iter().map(|l| file_name(&l.0)).collect();
    assert!(names.len() == l.len() && names.iter().all(|n| !n.contains(['/', ':', '?', '\\'])));
    assert!(l.iter().filter(|l| l.1).count() == 3);
}
#[cfg(test)]
#[test]
fn link_exceptions_become_rules() {
    let l = links("! opis\n$removeparam=gclid\n$removeparam=utm_source\n$removeparam=ref,doc\n$removeparam=/^x\\d$/\n||sklep.pl^$removeparam=utm_source\n||onet.pl^$removeparam=srcc\n*$removeparam=zly\n\
        @@||sklep.pl/a?$removeparam=utm_source\n@@||onet.pl/?utm=$removeparam\n@@||google.*/maps^$removeparam=ref\n@@/login?$removeparam=zly\n@@/osadzone^$removeparam=gclid,domain=x.com|y.com\na.pl##.reklama\n");
    let l: Vec<&str> = l.lines().skip(1).collect();
    assert_eq!(l[..2], ["$removeparam=gclid,to=~onet.pl|~x.com|~y.com", "$removeparam=utm_source,to=~onet.pl|~sklep.pl"]);
    assert!(l.len() == 3 && l[2].starts_with("$removeparam=ref,doc,to=~google.com|~google.pl|") && l[2].ends_with("|~onet.pl"), "{l:?}");
}
