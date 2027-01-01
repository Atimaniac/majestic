//! Stan przeglądarki: karty, polecenia i połączenie interfejsu z silnikiem.
use crate::{Account as UiAccount, Item, Main, Prefs, TabInfo, Theme, ads, gpu, marks, store::{self, *}, sync, vault::{self, Vault}, wake, web, win};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel, Weak};
use std::{cell::RefCell, path::PathBuf, rc::Rc, sync::atomic::Ordering::Relaxed, time::{Duration, Instant}};
use windows::Win32::Foundation::{HWND, RECT};

/// `view` to numer strony w silniku; zero, gdy karta jeszcze nie ma strony albo śpi.
pub struct Tab {
    pub id: i32, pub view: u64, pub title: String, pub url: String, pub icon: Option<slint::Image>, pub opening: bool,
    pub loading: bool, pub audio: bool, pub muted: bool, pub pinned: bool, pub private: bool, pub back: bool, pub fwd: bool, pub blocked: u32, pub used: Instant,
}
struct Download { id: i32, path: PathBuf, got: i64, all: i64, state: i32, op: u64 }

pub struct App {
    ui: Weak<Main>,
    pub tabs: Vec<Tab>, active: i32, next: i32, closed: Vec<String>, model: Rc<VecModel<TabInfo>>,
    pub set: Settings, marks: Vec<Bookmark>, history: Vec<Visit>, pub dirty: bool, visited: bool, pub gpu_on: bool,
    vault: Vault, account: sync::Account, busy: bool, csv: Option<PathBuf>, find_pass: String, find_hist: String, find_mark: String, bar_shown: usize, bar_width: i32, icons: std::collections::HashMap<String, Option<slint::Image>>, icon_sums: std::collections::HashMap<String, u64>,
    downloads: Vec<Download>, sig: u32, synced: u32, rect: RECT, queued: bool,
    /// Zgody na nieszyfrowane strony z kart prywatnych. Znikają razem z programem.
    pub http_once: Vec<String>,
    /// Strona, na której trwa szukanie. Zero, gdy pasek szukania jest zamknięty.
    finding: u64,
}
thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }
/// Krótki dostęp do stanu. Wewnątrz nie wolno wołać silnika stron, bo może od razu odpowiedzieć zdarzeniem.
pub fn with<R>(f: impl FnOnce(&mut App) -> R) -> R { APP.with(|a| f(a.borrow_mut().as_mut().expect("stan"))) }
fn ui() -> Option<Main> { with(|a| a.ui.upgrade()) }

impl App {
    pub fn tab(&mut self, id: i32) -> Option<&mut Tab> { self.tabs.iter_mut().find(|t| t.id == id) }
    fn cur(&self) -> Option<&Tab> { self.tabs.iter().find(|t| t.id == self.active) }
    pub fn shield(&self, page: &str) -> bool { self.set.ads && !host(page).is_some_and(|h| self.set.shield_off.contains(&h)) }
    pub fn visit(&mut self, id: i32) {
        let Some(t) = self.tab(id) else { return };
        if t.private || !t.url.starts_with("http") { return; }
        let v = Visit { title: if t.title.is_empty() { t.url.clone() } else { t.title.clone() }, url: t.url.clone(), time: now() };
        match self.history.last_mut() {
            Some(l) if l.url == v.url => l.title = v.title,
            _ => self.history.push(v),
        }
        if self.history.len() > 10_000 { self.history.drain(..1000); }
        self.dirty = true;
        self.visited = true;
    }
    /// Przypięte karty stoją zawsze na początku.
    fn pins(&self) -> usize { self.tabs.iter().take_while(|t| t.pinned).count() }
    fn save(&mut self) {
        self.dirty = false;
        if std::mem::take(&mut self.visited) { store::save("historia.json", self.history.clone()); }
        store::save("ustawienia.json", self.set.clone());
        let urls: Vec<String> = self.tabs.iter().filter(|t| !t.private && !t.url.is_empty()).map(|t| t.url.clone()).collect();
        store::save("karty.json", urls);
        // Osobny plik, bo starsze wersje czytają karty jako samą listę adresów.
        let pins: Vec<String> = self.tabs.iter().filter(|t| t.pinned).map(|t| t.url.clone()).collect();
        store::save("przypiete.json", pins);
    }
    /// Hasło kopii na Dysku Google leży w sejfie, jeśli sejf ma PIN. Inaczej kopia byłaby obejściem PIN-u.
    fn save_account(&mut self) -> bool {
        if !self.vault.has_pin() { return self.account.save(); }
        if !self.vault.closed() && self.account.pass != *self.vault.copy_pass {
            self.vault.copy_pass = self.account.pass.clone().into();
            if !self.vault.save() { return false; }
        }
        sync::Account { pass: String::new(), ..self.account.clone() }.save()
    }
    fn close_vault(&mut self) -> bool {
        let y = self.vault.close();
        if y { zeroize::Zeroize::zeroize(&mut self.account.pass); }
        y
    }
    fn hints(&self, q: &str) -> Vec<Item> {
        if q.trim_start().starts_with('!') { return bang_hints(q); }
        let q = q.trim().to_lowercase();
        if q.is_empty() { return vec![]; }
        let mut seen = std::collections::HashSet::new();
        let m = self.marks.iter().map(|b| (&b.title, &b.url));
        let h = self.history.iter().rev().map(|v| (&v.title, &v.url));
        m.chain(h).filter(|(t, u)| (t.to_lowercase().contains(&q) || u.to_lowercase().contains(&q)) && seen.insert(u.to_string())).take(5).map(|(t, u)| item(0, t, u, "")).collect()
    }
}
/// Dokładny host, razem z „www.”.
fn full_host(u: &str) -> Option<String> { url::Url::parse(u).ok()?.host_str().map(String::from) }
pub fn host(u: &str) -> Option<String> { url::Url::parse(u).ok()?.host_str().map(|h| h.trim_start_matches("www.").to_string()) }
fn item(id: i32, a: &str, b: &str, c: &str) -> Item { Item { id, a: a.into(), b: b.into(), c: c.into(), ..Default::default() } }
fn list(v: Vec<Item>) -> ModelRc<Item> { ModelRc::new(VecModel::from(v)) }

/// Skróty wyszukiwania: (skrót, nazwa, adres, parametr z szukanym tekstem).
const BANGS: [(&str, &str, &str, &str); 14] = [
    ("yt", "YouTube", "https://www.youtube.com/results", "search_query"), ("w", "Wikipedia", "https://pl.wikipedia.org/w/index.php", "search"), ("wen", "Wikipedia ang.", "https://en.wikipedia.org/w/index.php", "search"),
    ("m", "Mapy", "https://www.google.com/maps/search/?api=1", "query"), ("tl", "Tłumacz", "https://translate.google.com/?sl=auto&tl=pl", "text"), ("i", "Obrazy", "https://www.google.com/search?udm=2", "q"),
    ("al", "Allegro", "https://allegro.pl/listing", "string"), ("gh", "GitHub", "https://github.com/search", "q"), ("r", "Reddit", "https://www.reddit.com/search/", "q"), ("st", "Steam", "https://store.steampowered.com/search/", "term"),
    ("g", "Google", "https://www.google.com/search", "q"), ("b", "Brave", "https://search.brave.com/search", "q"), ("d", "DuckDuckGo", "https://duckduckgo.com/", "q"), ("bing", "Bing", "https://www.bing.com/search", "q"),
];
/// „!yt kot” albo „kot !yt”: nazwa strony, szukany tekst i adres. Sam skrót otwiera stronę główną.
fn bang(s: &str) -> Option<(&'static str, String, String)> {
    let words: Vec<&str> = s.split_whitespace().collect();
    let find = |w: &str| w.strip_prefix('!').and_then(|k| BANGS.iter().find(|b| b.0.eq_ignore_ascii_case(k)));
    let (b, rest) = match (find(words.first()?), find(words.last()?)) { (Some(b), _) => (b, &words[1..]), (_, Some(b)) => (b, &words[..words.len() - 1]), _ => return None };
    let q = rest.join(" ");
    let u = if q.is_empty() { url::Url::parse(b.2).ok()?.join("/").ok()? } else { url::Url::parse_with_params(b.2, [(b.3, &q)]).ok()? };
    Some((b.1, q, u.into()))
}
fn bang_hints(s: &str) -> Vec<Item> {
    if let Some((n, q, u)) = bang(s).filter(|b| !b.1.is_empty()) { return vec![item(0, &format!("{n}: {q}"), &u, "")]; }
    let k = s.trim().trim_start_matches('!').to_lowercase();
    BANGS.iter().filter(|b| b.0.starts_with(&k)).map(|b| item(0, &format!("!{}  {}", b.0, b.1), &format!("!{}", b.0), "")).collect()
}

/// Z tego, co wpisano, robi adres albo wyszukiwanie.
pub fn address(s: &str, engine: i32) -> Option<String> {
    let s = s.trim();
    if s.is_empty() { return None; }
    let low = s.to_lowercase();
    if ["http://", "https://", "file://", "about:", "view-source:"].iter().any(|p| low.starts_with(p)) { return Some(s.into()); }
    if let Some((_, _, u)) = bang(s) { return Some(u); }
    let h = s.split(['/', '?', '#']).next().unwrap_or("");
    let name = h.rsplit_once(':').filter(|(_, p)| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())).map_or(h, |x| x.0);
    let local = name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::Ipv4Addr>().is_ok();
    let domain = name.contains('.') && !name.starts_with('.') && !name.ends_with('.') && name.rsplit('.').next().is_some_and(|t| t.len() > 1 && t.chars().all(|c| c.is_alphabetic() || c == '-') || t.starts_with("xn--"));
    if !s.contains(char::is_whitespace) && (local || domain) && !h.contains('@') { return Some(format!("{}://{s}", if local { "http" } else { "https" })); }
    let e = ["https://www.google.com/search", "https://search.brave.com/search", "https://duckduckgo.com/", "https://www.bing.com/search"][engine.clamp(0, 3) as usize];
    url::Url::parse_with_params(e, [("q", s)]).ok().map(Into::into)
}

pub fn shortcut(k: &str, ctrl: bool, shift: bool, alt: bool) -> Option<(&'static str, i32)> {
    Some(match (ctrl, shift, alt, k) {
        (true, false, false, "t") => ("new", 0), (true, true, false, "t") => ("reopen", 0), (true, true, false, "n") => ("private", 0),
        (true, false, false, "w") => ("close", 0), (true, false, false, "l") | (false, false, true, "d") => ("address", 0),
        (true, false, false, "r") | (false, false, false, "f5") => ("reload", 0), (true, false, false, "d") => ("star", 0),
        (true, true, false, "b") => ("bar", 0), (true, true, false, "o") => ("panel", 6),
        (true, false, false, "f") => ("find", 0), (false, false, false, "f3") | (true, false, false, "g") => ("find-step", 1), (false, true, false, "f3") | (true, true, false, "g") => ("find-step", -1),
        (true, false, false, "m") => ("mute", 0),
        (true, false, false, "h") => ("panel", 4), (true, false, false, "j") => ("panel", 3),
        (true, false, false, "tab") => ("cycle", 1), (true, true, false, "tab") => ("cycle", -1),
        (false, false, false, "f11") => ("full", 0), (false, false, true, "left") => ("back", 0), (false, false, true, "right") => ("forward", 0),
        (true, false, false, d) if d.len() == 1 && ("1"..="9").contains(&d) => ("nth", d.parse().unwrap_or(1)),
        _ => return None,
    })
}

pub fn note(s: &str) {
    let s = s.to_string();
    if let Some(u) = ui() { u.set_status(s.clone().into()); }
    let w = with(|a| a.ui.clone());
    Timer::single_shot(Duration::from_secs(8), move || if let Some(u) = w.upgrade() && u.get_status() == s.as_str() { u.set_status("".into()); });
}
pub fn status(s: &str) { if let Some(u) = ui() { u.set_status(s.into()); } }

pub fn new_tab(url: &str, private: bool, go: bool) -> i32 {
    let id = with(|a| {
        a.next += 1;
        let t = Tab { id: a.next, title: String::new(), view: 0, url: url.into(), icon: None, opening: go && !url.is_empty(), loading: false, audio: false, muted: false, pinned: false, private,
            back: false, fwd: false, blocked: 0, used: Instant::now() };
        let at = a.tabs.iter().position(|t| t.id == a.active).filter(|_| go && !url.is_empty()).map_or(a.tabs.len(), |i| (i + 1).max(a.pins()));
        a.tabs.insert(at, t);
        a.dirty = true;
        if go { a.active = a.next; }
        a.next
    });
    if go { show_active(); }
    id
}
fn activate(id: i32) {
    let load = with(|a| {
        let old = a.active;
        if let Some(t) = a.tab(old) { t.used = Instant::now(); }
        a.active = id;
        let t = a.tab(id)?;
        t.used = Instant::now();
        // Karta z poprzedniej sesji ładuje się dopiero, gdy się na nią wejdzie.
        if t.view == 0 && !t.opening && !t.url.is_empty() { t.opening = true; return Some(t.url.clone()); }
        None
    });
    show_active();
    if let Some(m) = ui() { m.set_hints(list(vec![])); m.invoke_blur(); }
    if let Some(u) = load { web::open(id, &u); }
}
/// Adres dla silnika. Sama wpisana domena idzie jako http://, bo w trybie tylko HTTPS silnik i tak łączy się szyfrowanym
/// połączeniem, a gdy strona go nie ma, pyta. Przy https:// skończyłoby się na błędzie.
fn asked(typed: &str, url: &str, https_only: bool) -> String {
    match url.strip_prefix("https://") { Some(r) if https_only && r == typed.trim() => format!("http://{r}"), _ => url.into() }
}
fn go(s: &str) {
    let Some((u, id, view, opening, ask)) = with(|a| { let u = address(s, a.set.search)?; let k = asked(s, &u, a.set.https); let c = a.cur()?; Some((u, c.id, c.view, c.opening, k)) }) else { return };
    with(|a| if let Some(t) = a.tab(id) { t.url = u.clone(); t.loading = true; t.opening = true; });
    if let Some(m) = ui() { m.set_hints(list(vec![])); m.invoke_blur(); }
    show_active();
    if view != 0 { web::navigate(view, &ask); focus_page(); } else if !opening { web::open(id, &ask); }
}
fn close(id: i32) {
    let (view, next, last) = with(|a| {
        let Some(i) = a.tabs.iter().position(|t| t.id == id) else { return (0, 0, false) };
        let t = a.tabs.remove(i);
        if !t.private && !t.url.is_empty() { a.closed.push(t.url.clone()); if a.closed.len() > 30 { a.closed.remove(0); } }
        a.dirty = true;
        let n = if a.active == id { a.tabs.get(i.min(a.tabs.len().saturating_sub(1))).map_or(0, |t| t.id) } else { 0 };
        (t.view, n, a.tabs.is_empty())
    });
    if view != 0 { web::tell(view, "destroy"); }
    if last { new_tab("", false, true); } else if next != 0 { activate(next); }
    refresh();
}
pub fn show_active() {
    let (v, r) = with(|a| (a.cur().filter(|t| !t.url.is_empty()).map_or(0, |t| t.view), a.rect));
    if with(|a| a.finding != 0 && a.finding != v) { find_end(); }
    if let Some(u) = ui() { web::show(v, r, u.window().scale_factor()); }
    refresh();
}
fn find_text(q: &str) {
    let v = with(|a| a.finding);
    if v == 0 { return; }
    web::find(v, q);
    if q.is_empty() && let Some(u) = ui() { u.set_found("".into()); }
}
/// Po wczytaniu nowej strony w tej samej karcie szuka tego samego jeszcze raz.
pub fn find_again(id: i32) {
    if with(|a| { let v = a.finding; v != 0 && a.tab(id).is_some_and(|t| t.view == v) }) && let Some(u) = ui() { find_text(&u.get_find_text()); }
}
/// Wynik szukania: numer trafienia od zera i liczba wszystkich, a przy minus jeden brak odpowiedzi.
pub fn found(view: u64, n: u32, all: i64) {
    if with(|a| a.finding != view) { return; }
    let Some(u) = ui() else { return };
    let none = all == 0 && !u.get_find_text().is_empty();
    u.set_found(if none { "Brak wyników".into() } else if all > 0 { format!("{} z {all}", n + 1) } else { String::new() }.into());
    u.set_found_none(none);
}
fn find_end() {
    let v = with(|a| std::mem::take(&mut a.finding));
    if v == 0 { return; }
    web::find(v, "");
    let Some(u) = ui() else { return };
    // To, czego szukano w karcie prywatnej, nie zostaje w pasku.
    if with(|a| a.tabs.iter().find(|t| t.view == v).is_none_or(|t| t.private)) { u.set_find_text("".into()); }
    u.set_found("".into());
    u.set_finding(false);
}
pub fn focus_page() { if with(|a| a.cur().is_some_and(|t| t.view != 0 && !t.url.is_empty())) { web::send(serde_json::json!({"c": "focus"})); } }
/// Karta otwarta przez stronę: silnik już ją ma, trzeba tylko dodać ją do listy.
pub fn adopt(view: u64, private: bool, go: bool) {
    let id = new_tab("about:blank", private, false);
    with(|a| if let Some(t) = a.tab(id) { t.view = view; t.opening = true; });
    if go { activate(id); }
}
fn layout() {
    let Some(u) = ui() else { return };
    let s = u.window().scale_factor();
    let p = |v: f32| (v * s).round() as i32;
    let r = RECT { left: p(u.get_web_x()), top: p(u.get_web_y()), right: p(u.get_web_x() + u.get_web_w()), bottom: p(u.get_web_y() + u.get_web_h()) };
    for (i, v) in [p(u.get_drag_x()), p(u.get_drag_x() + u.get_drag_w()), if u.get_fullscreen() { 0 } else { p(u.get_drag_h()) }].into_iter().enumerate() { win::DRAG[i].store(v, Relaxed); }
    u.set_maxed(u.window().is_maximized());
    with(|a| a.rect = r);
    if with(|a| a.bar_width) != (u.window().size().width as f32 / s) as i32 { show_marks(); }
    show_active();
}
pub fn fullscreen(on: bool) {
    let Some(u) = ui() else { return };
    u.set_fullscreen(on);
    u.window().set_fullscreen(on);
    Timer::single_shot(Duration::from_millis(60), layout);
}
/// Użytkownik zgodził się otworzyć stronę, która nie ma HTTPS.
pub fn allow_http(id: i32, url: &str) {
    let Some(h) = full_host(url) else { return };
    let view = with(|a| {
        let t = a.tab(id)?;
        let (v, private) = (t.view, t.private);
        let l = if private { &mut a.http_once } else { a.dirty = true; &mut a.set.http_ok };
        if !l.contains(&h) { l.push(h); }
        Some(v)
    });
    let Some(v) = view else { return };
    web::rules();
    web::navigate(v, url);
    show_prefs();
}
/// Strona albo cały silnik (None) przestał działać.
pub fn failed(id: Option<i32>) {
    with(|a| for t in a.tabs.iter_mut().filter(|t| id.is_none_or(|i| t.id == i)) { t.view = 0; t.opening = false; t.loading = false; t.audio = false; });
    if id.is_none() { cut_downloads(); }
    note("Strona przestała działać. Odśwież ją, żeby wróciła.");
    show_active();
}
/// Po celowym restarcie silnika: wczytuje na nowo tylko bieżącą kartę.
pub fn forget_views() {
    cut_downloads();
    let id = with(|a| { for t in &mut a.tabs { t.view = 0; t.opening = false; t.loading = false; } a.active });
    activate(id);
}
/// Pobierania znikają razem z silnikiem, a następny może użyć tych samych numerów.
fn cut_downloads() {
    with(|a| for d in &mut a.downloads { d.op = u64::MAX; if d.state == 0 { d.state = 2; } });
    show_downloads();
}
pub fn download(op: u64, path: &str, got: i64, all: i64, state: i32) {
    let new = with(|a| {
        if let Some(d) = a.downloads.iter_mut().find(|d| d.op == op && d.state == 0) { d.got = got; d.all = all; d.state = state; if !path.is_empty() { d.path = path.into(); } return false; }
        if a.downloads.iter().any(|d| d.op == op) { return false; }
        a.next += 1;
        a.downloads.insert(0, Download { id: a.next, path: path.into(), got, all, state, op });
        true
    });
    if new && let Some(u) = ui() { u.set_panel(3); }
    show_downloads();
}
fn mb(n: i64) -> String { if n < 1 << 20 { format!("{} kB", n >> 10) } else { format!("{:.1} MB", n as f64 / 1048576.0).replace('.', ",") } }
fn show_downloads() {
    let v = with(|a| a.downloads.iter().map(|d| {
        let name = d.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let s = match d.state { 1 => format!("Gotowe, {}", mb(d.got)), 2 => "Przerwane".into(), _ if d.all > 0 => format!("{} z {}", mb(d.got), mb(d.all)), _ => mb(d.got) };
        Item { n: if d.state == 1 { 1.0 } else if d.all > 0 { d.got as f32 / d.all as f32 } else { 0.0 }, ..item(d.id, &name, &s, if d.state == 0 { "run" } else { "end" }) }
    }).collect::<Vec<_>>());
    if let Some(u) = ui() { u.set_downloads(list(v)); }
}

/// Odświeża interfejs najwyżej raz na obieg pętli, nawet gdy silnik zgłosi sto zdarzeń naraz.
pub fn refresh() {
    if with(|a| std::mem::replace(&mut a.queued, true)) { return; }
    Timer::single_shot(Duration::from_millis(15), refresh_now);
}
fn refresh_now() {
    let Some(u) = ui() else { return };
    with(|a| {
        a.queued = false;
        let rows: Vec<TabInfo> = a.tabs.iter().map(|t| TabInfo { id: t.id, title: (if !t.title.is_empty() { t.title.clone() } else if t.url.is_empty() { if t.private { "Prywatna".into() } else { "Start".into() } } else { host(&t.url).unwrap_or_else(|| t.url.clone()) }).into(),
            has_icon: t.icon.is_some(), icon: t.icon.clone().unwrap_or_default(), loading: t.loading, asleep: t.view == 0 && !t.opening && !t.url.is_empty(), audio: t.audio, muted: t.muted, pinned: t.pinned, private: t.private }).collect();
        while a.model.row_count() > rows.len() { a.model.remove(a.model.row_count() - 1); }
        for (i, r) in rows.into_iter().enumerate() { if i < a.model.row_count() { if a.model.row_data(i).as_ref() != Some(&r) { a.model.set_row_data(i, r); } } else { a.model.push(r); } }
        u.set_active(a.active);
        u.set_pins(a.pins() as i32);
        u.set_total(a.set.blocked_total.to_string().into());
        u.set_list_state(if a.set.ads { ads::STATE.load(Relaxed) } else { 0 });
        let Some(t) = a.cur() else { return };
        u.set_show_start(t.url.is_empty());
        if u.get_url() != t.url.as_str() { u.set_url(t.url.clone().into()); }
        u.set_secure(t.url.starts_with("https:") || t.url.starts_with("about:") || t.url.starts_with("file:"));
        u.set_loading(t.loading); u.set_can_back(t.back); u.set_can_forward(t.fwd); u.set_private(t.private);
        u.set_starred(a.marks.iter().any(|b| b.url == t.url));
        u.set_shield(a.shield(&t.url));
        u.set_shield_count(t.blocked.to_string().into());
        let o = vault::origin(&t.url).unwrap_or_default();
        u.set_logins(a.vault.for_origin(&o).len() as i32);
        u.set_site(o.into());
    });
}
/// Pozycja paska: zakładka albo folder. `id` to numer zakładki, a dla folderu numer pierwszej w nim.
struct Entry { id: usize, name: String, folder: bool }
impl App {
    fn icon(&mut self, url: &str) -> Option<slint::Image> {
        let h = host(url)?;
        self.icons.entry(h).or_insert_with_key(|h| marks::load_icon(h)).clone()
    }
    fn name(b: &Bookmark) -> String { if b.title.is_empty() { host(&b.url).unwrap_or_else(|| b.url.clone()) } else { b.title.clone() } }
    fn bar(&self) -> Vec<Entry> {
        let mut seen = std::collections::HashSet::new();
        self.marks.iter().enumerate().filter_map(|(id, b)| {
            if b.folder.is_empty() { return Some(Entry { id, name: b.title.clone(), folder: false }); }
            let top = b.folder.split(" / ").next().unwrap_or("");
            seen.insert(top).then(|| Entry { id, name: top.into(), folder: true })
        }).collect()
    }
    fn mark_item(&mut self, id: usize, name: &str, note: &str) -> Item {
        let url = self.marks[id].url.clone();
        let pic = self.icon(&url);
        Item { has_pic: pic.is_some(), pic: pic.unwrap_or_default(), ..item(id as i32, name, &url, note) }
    }
}
/// Ikonę zapamiętuje tylko dla stron z zakładek i nigdy z karty prywatnej.
pub fn keep_icon(id: i32, w: u32, h: u32, px: &str) {
    use base64::Engine as _;
    let ok = with(|a| {
        let t = a.tab(id).filter(|t| !t.private && t.icon.is_some())?;
        let (n, pic) = (host(&t.url)?, t.icon.clone());
        if !a.marks.iter().any(|b| host(&b.url).as_deref() == Some(n.as_str())) { return None; }
        // Strony wysyłają tę samą ikonę wiele razy, a przebudowa paska kosztuje.
        let mut s = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(px, &mut s);
        let s = std::hash::Hasher::finish(&s);
        if a.icon_sums.insert(n.clone(), s) == Some(s) { return None; }
        a.icons.insert(n.clone(), pic);
        Some(n)
    });
    let Some(n) = ok else { return };
    if let Ok(b) = base64::engine::general_purpose::STANDARD.decode(px) { marks::save_icon(&n, w, h, &b); }
    show_marks();
}
fn save_marks() {
    with(|a| { a.sig += 1; store::save("zakladki.json", a.marks.clone()); });
    show_marks(); refresh();
}
fn show_marks() {
    let Some(u) = ui() else { return };
    let width = u.window().size().width as f32 / u.window().scale_factor();
    let open = u.get_panel() == 6;
    let (bar, dials, all, more, total, on) = with(|a| {
        a.bar_width = width as i32;
        let e = a.bar();
        let w: Vec<f32> = win::text_widths(&e.iter().map(|e| e.name.as_str()).collect::<Vec<_>>()).into_iter().map(|t| if t == 0.0 { 32.0 } else { (t.ceil() + 40.0).min(170.0) }).collect();
        // Najpierw próba bez przycisku », a gdy się nie mieści, z miejscem na niego.
        let fit = |room: f32| { let mut x = 0.0; w.iter().take_while(|w| { x += **w + 2.0; x <= room }).count() };
        let mut n = fit(width - 62.0);
        if n < e.len() { n = fit(width - 98.0); }
        a.bar_shown = n;
        let bar: Vec<Item> = e.iter().take(n).zip(&w).map(|(e, w)| {
            let i = if e.folder { item(e.id as i32, &e.name, "", "folder") } else { a.mark_item(e.id, &e.name, "") };
            Item { n: *w, ..i }
        }).collect();
        let links: Vec<usize> = e.iter().filter(|e| !e.folder).map(|e| e.id).take(16).collect();
        let dials: Vec<Item> = links.into_iter().map(|i| { let n = App::name(&a.marks[i]); a.mark_item(i, &n, &n.chars().next().unwrap_or('?').to_uppercase().to_string()) }).collect();
        let q = a.find_mark.to_lowercase();
        // Pełna lista jest tylko w panelu. Bez tego każda zmiana szerokości okna budowałaby ją od nowa.
        let hit: Vec<usize> = a.marks.iter().enumerate().filter(|(_, b)| open && (q.is_empty() || b.title.to_lowercase().contains(&q) || b.url.to_lowercase().contains(&q) || b.folder.to_lowercase().contains(&q))).map(|(i, _)| i).collect();
        let all: Vec<Item> = hit.into_iter().map(|i| { let (n, f) = (App::name(&a.marks[i]), a.marks[i].folder.clone()); a.mark_item(i, &n, &f) }).collect();
        (bar, dials, all, n < e.len(), a.marks.len(), a.set.bar)
    });
    u.set_bookmarks(list(bar)); u.set_dials(list(dials)); u.set_marks(list(all)); u.set_more_marks(more); u.set_marks_total(total as i32); u.set_show_bar(on);
}
/// Rozwijane menu z zakładkami: folder albo to, co nie zmieściło się na pasku.
fn marks_menu(v: Vec<(String, Pick)>) {
    let t: Vec<String> = v.iter().map(|(t, _)| { let mut s: String = t.chars().take(60).collect(); if s.len() < t.len() { s.push('…'); } if s.is_empty() { " ".into() } else { s } }).collect();
    let Some((_, p)) = win::menu(&t).checked_sub(1).and_then(|i| v.into_iter().nth(i)) else { return };
    match p { Pick::Mark(i) => act("mark-go", i as i32), Pick::Folder(f) => marks_menu(folder(&f)) }
}
enum Pick { Mark(usize), Folder(String) }
/// Zawartość folderu: podfoldery na górze, potem strony.
fn folder(f: &str) -> Vec<(String, Pick)> {
    with(|a| {
        let (deep, mut subs) = (format!("{f} / "), Vec::<String>::new());
        for b in &a.marks { if let Some(n) = b.folder.strip_prefix(&deep).and_then(|r| r.split(" / ").next()) && !subs.iter().any(|s| s == n) { subs.push(n.into()); } }
        subs.into_iter().map(|n| (format!("{n}  ›"), Pick::Folder(format!("{deep}{n}"))))
            .chain(a.marks.iter().enumerate().filter(|(_, b)| b.folder == f).map(|(i, b)| (App::name(b), Pick::Mark(i)))).collect()
    })
}
fn import_marks(r: Result<Vec<Bookmark>, String>) {
    match r {
        Ok(v) => { let (n, skip) = with(|a| { a.icons.clear(); marks::merge(&mut a.marks, v) }); save_marks(); note(&format!("Zakładki dodane: {n}, pominięte powtórzenia: {skip}.")); }
        Err(e) => note(&e),
    }
}
const CLOSED: &str = "Najpierw otwórz sejf (kłódka na pasku).";
/// Zamyka sejf na PIN: po bezczynności, po zablokowaniu Windows i na życzenie.
pub fn close_vault(why: &str) {
    if with(|a| a.close_vault()) { note(why); show_passwords(); show_prefs(); }
}
fn open_vault(pin: &str) -> bool {
    let ok = with(|a| { let ok = a.vault.unlock(pin); if ok { a.account.pass = a.vault.copy_pass.to_string(); } ok });
    if ok { show_passwords(); show_prefs(); } else { note("To nie jest PIN tego sejfu."); }
    ok
}
/// Pusty PIN usuwa zabezpieczenie.
fn set_pin(pin: &str) -> bool {
    let ok = with(|a| {
        if a.vault.closed() { return false; }
        a.vault.copy_pass = a.account.pass.clone().into();
        // Hasło kopii musi najpierw trafić w nowe miejsce, a dopiero potem zniknąć ze starego.
        a.vault.set_pin((!pin.is_empty()).then_some(pin)) && a.save_account()
    });
    note(match (ok, pin.is_empty()) { (true, true) => "Sejf nie ma już PIN-u.", (true, false) => "Sejf ma PIN i zamyka się po 5 minutach bez używania.", _ => "Nie udało się zmienić PIN-u." });
    show_passwords();
    ok
}
fn show_passwords() {
    let (v, n, csv) = with(|a| {
        let q = a.find_pass.to_lowercase();
        (a.vault.items.iter().enumerate().filter(|(_, l)| q.is_empty() || l.origin.contains(&q) || l.user.to_lowercase().contains(&q)).map(|(i, l)| item(i as i32, l.origin.split("://").last().unwrap_or(""), &l.user, "")).collect(), a.vault.items.len(), a.csv.is_some())
    });
    if let Some(u) = ui() { u.set_passwords(list(v)); u.set_pass_total(n as i32); u.set_csv_left(csv); u.set_vault_locked(with(|a| a.vault.locked)); u.set_vault_pin(with(|a| if a.vault.closed() { 1 } else if a.vault.has_pin() { 2 } else { 0 })); }
    refresh();
}
fn show_history() {
    let v = with(|a| { let q = a.find_hist.to_lowercase(); a.history.iter().rev().filter(|v| q.is_empty() || v.title.to_lowercase().contains(&q) || v.url.contains(&q)).take(500).map(|v| item(0, &v.title, &v.url, &win::when(v.time))).collect() });
    if let Some(u) = ui() { u.set_history(list(v)); }
}
fn show_prefs() {
    let Some(u) = ui() else { return };
    with(|a| {
        let s = &a.set;
        u.set_prefs(Prefs { tint: s.tint, search: s.search, ads: s.ads, cookies: s.cookies, gpu: s.gpu, sleep: s.sleep, restore: s.restore, dark: s.dark, bar: s.bar,
            https: s.https, gpc: s.gpc, dns: s.dns, forget: s.forget, kept: s.keep.join(", ").into(), plain: (s.http_ok.len() + a.http_once.len()) as i32 });
        u.global::<Theme>().set_tint(s.tint);
        u.set_gpu(if a.gpu_on { "wł." } else { "wył." }.into());
        let c = &a.account;
        u.set_account(UiAccount { exists: !c.nick.is_empty(), nick: c.nick.clone().into(), email: c.email.clone().into(), linked: !c.refresh.is_empty(), client: !c.client_id.is_empty(),
            passwords: c.with_passwords, history: c.with_history, last: if c.last == 0 { "jeszcze nie było".into() } else { win::when(c.last).into() }, busy: a.busy });
        u.set_lists_info(ads::info().into());
    });
}
fn start_ads(force: bool) {
    let c = with(|a| a.set.cookies);
    ads::start(c, force, move |new| { let _ = slint::invoke_from_event_loop(move || { if new && (force || web::without_lists()) { web::restart(); } show_prefs(); refresh(); }); });
}

fn pref(k: &str, v: i32) {
    let on = v != 0;
    with(|a| { match k {
        "tint" => a.set.tint = v, "search" => a.set.search = v, "ads" => a.set.ads = on, "cookies" => a.set.cookies = on, "gpu" => a.set.gpu = on,
        "sleep" => a.set.sleep = v, "restore" => a.set.restore = on, "dark" => a.set.dark = on, "bar" => a.set.bar = on,
        "https" => a.set.https = on, "gpc" => a.set.gpc = on, "dns" => a.set.dns = v, "forget" => a.set.forget = on,
        "acc-pass" => { a.account.with_passwords = on; a.save_account(); } "acc-hist" => { a.account.with_history = on; a.save_account(); }
        _ => {}
    } a.sig += 1; a.dirty = true; });
    match k {
        "cookies" => start_ads(true),
        "bar" => show_marks(),
        "https" | "gpc" | "dns" => web::rules(),
        "dark" => for v in with(|a| a.tabs.iter().map(|t| t.view).chain([0]).collect::<Vec<_>>()) { web::dark(v, on); },
        "ads" => { if on && web::without_lists() { web::restart(); } else { web::shield(); } }
        _ => {}
    }
    show_prefs();
    refresh();
}

fn background<T: Send + 'static>(job: impl FnOnce() -> Result<T, String> + Send + 'static, done: impl FnOnce(T) -> String + Send + 'static) {
    if with(|a| std::mem::replace(&mut a.busy, true)) { return; }
    show_prefs();
    std::thread::spawn(move || {
        let r = job();
        let _ = slint::invoke_from_event_loop(move || {
            with(|a| a.busy = false);
            let m = match r { Ok(v) => done(v), Err(e) => e };
            show_prefs();
            note(&m);
        });
    });
}
fn push() {
    if with(|a| a.vault.closed()) { return note(CLOSED); }
    let (acc, p, sig) = with(|a| {
        let c = a.account.clone();
        (c.clone(), sync::Profile { nick: c.nick.clone(), settings: a.set.clone(), bookmarks: a.marks.clone(), tabs: a.tabs.iter().filter(|t| !t.private && !t.url.is_empty()).map(|t| t.url.clone()).collect(),
            history: if c.with_history { a.history.clone() } else { vec![] }, logins: if c.with_passwords { a.vault.items.clone() } else { vec![] } }, a.sig)
    });
    background(move || sync::push(&sync::Api::default(), &acc, &p), move |_| { with(|a| { a.account.last = now(); a.synced = sig; a.save_account(); }); "Kopia profilu jest na Twoim Dysku Google.".into() });
}
fn restore(p: sync::Profile) -> String {
    let (n, urls) = with(|a| {
        let total = a.set.blocked_total.max(p.settings.blocked_total);
        a.set = Settings { blocked_total: total, ..p.settings };
        for b in p.bookmarks { if !a.marks.iter().any(|m| m.url == b.url) { a.marks.push(b); } }
        store::save("zakladki.json", a.marks.clone());
        a.visited = true;
        for v in p.history { if !a.history.contains(&v) { a.history.push(v); } }
        a.history.sort_by_key(|v| v.time);
        // Sejf mógł się zamknąć w trakcie pobierania.
        let n = if a.vault.closed() { (0, 0) } else { let n = a.vault.merge(p.logins); a.vault.save(); n };
        let have: Vec<String> = a.tabs.iter().map(|t| t.url.clone()).collect();
        a.save();
        (n.0 + n.1, p.tabs.into_iter().filter(|u| !have.contains(u)).collect::<Vec<_>>())
    });
    for u in urls { new_tab(&u, false, false); }
    show_marks(); show_passwords(); show_history(); refresh();
    format!("Przywrócono profil (hasła: {n}).")
}

pub fn act(name: &str, n: i32) {
    let (id, view) = with(|a| a.cur().map(|t| (t.id, t.view)).unwrap_or((0, 0)));
    if matches!(name, "fill" | "import" | "copy-user" | "copy-pass" | "pass-del") { with(|a| a.vault.touch()); }
    match name {
        "tab" => activate(n),
        "tab-close" => close(n),
        // Przypięta karta zamyka się tylko z menu, żeby nie zniknęła przez pomyłkę.
        "close" | "tab-middle" => { let n = if name == "close" { id } else { n }; if with(|a| a.tab(n).is_some_and(|t| t.pinned)) { note("Ta karta jest przypięta. Zamkniesz ją z menu pod prawym przyciskiem."); } else { close(n); } }
        "tab-menu" => {
            let Some((pin, muted, can)) = with(|a| a.tab(n).map(|t| (t.pinned, t.muted, t.pinned || !t.private && !t.url.is_empty()))) else { return };
            let mut l = vec![(if muted { "Włącz dźwięk" } else { "Wycisz" }, "mute"), ("", ""), ("Zamknij", "tab-close")];
            if can { l.insert(0, (if pin { "Odepnij" } else { "Przypnij" }, "pin")); }
            let t: Vec<String> = l.iter().map(|x| x.0.into()).collect();
            if let Some(x) = win::menu(&t).checked_sub(1).and_then(|i| l.get(i)) { act(x.1, n); }
        }
        "pin" => {
            with(|a| if let Some(i) = a.tabs.iter().position(|t| t.id == n) { let mut t = a.tabs.remove(i); t.pinned = !t.pinned; let at = a.pins(); a.tabs.insert(at, t); a.dirty = true; });
            refresh();
        }
        "mute" => {
            let r = with(|a| a.tab(if n == 0 { id } else { n }).map(|t| { t.muted = !t.muted; (t.view, t.muted) }));
            if let Some((v, on)) = r && v != 0 { web::mute(v, on); }
            refresh();
        }
        "find" => if view != 0 {
            with(|a| a.finding = view);
            win::focus();
            if let Some(u) = ui() { u.set_finding(true); find_text(&u.get_find_text()); u.invoke_focus_find(); }
        },
        "find-step" => if with(|a| a.finding) == 0 { act("find", 0); } else { web::find_step(view, n); },
        "find-close" => { find_end(); act("web-focus", 0); }
        "new" | "private" => { new_tab("", name == "private", true); act("address", 0); }
        "reopen" => if let Some(u) = with(|a| a.closed.pop()) { let i = new_tab(&u, false, true); web::open(i, &u); },
        "cycle" | "nth" => { let t = with(|a| { let c = a.tabs.len() as i32; let i = a.tabs.iter().position(|t| t.id == a.active).unwrap_or(0) as i32; a.tabs[if name == "nth" { if n == 9 { c - 1 } else { (n - 1).min(c - 1) } } else { (i + n).rem_euclid(c) } as usize].id }); activate(t); }
        "address" => { win::focus(); if let Some(u) = ui() { u.invoke_focus_address(); } }
        "web-focus" => { if let Some(u) = ui() { u.invoke_blur(); } focus_page(); }
        "back" => web::step(view, -1),
        "forward" => web::step(view, 1),
        "reload" => if view != 0 { web::tell(view, "reload"); } else { activate(id); },
        "stop" => web::tell(view, "stop"),
        "home" => { if with(|a| a.cur().is_some_and(|t| !t.url.is_empty())) { new_tab("", false, true); } }
        "full" => { let on = ui().is_some_and(|u| u.get_fullscreen()); if on && view != 0 { web::tell(view, "unfull"); } fullscreen(!on); }
        "min" => if let Some(u) = ui() { u.window().set_minimized(true); },
        "max" => if let Some(u) = ui() { let m = u.window().is_maximized(); u.window().set_maximized(!m); Timer::single_shot(Duration::from_millis(50), layout); },
        "quit" => { with(|a| a.save()); win::vanish(); let _ = slint::quit_event_loop(); }
        "panel" => {
            if let Some(u) = ui() { u.set_panel(if u.get_panel() == n { 0 } else { n }); }
            // Panel otwiera się z pustym polem szukania.
            with(|a| for f in [&mut a.find_pass, &mut a.find_hist, &mut a.find_mark] { f.clear(); });
            match n { 2 => show_passwords(), 4 => show_history(), 6 => show_marks(), _ => show_prefs() }
        }
        "star" => {
            with(|a| { let Some((u, t)) = a.cur().filter(|t| !t.url.is_empty()).map(|t| (t.url.clone(), t.title.clone())) else { return };
                if let Some(i) = a.marks.iter().position(|b| b.url == u) { a.marks.remove(i); } else { a.marks.push(Bookmark { title: if t.is_empty() { host(&u).unwrap_or_default() } else { t }, url: u, folder: String::new() }); }
            });
            save_marks();
        }
        "bar" => { let on = with(|a| a.set.bar); pref("bar", !on as i32); }
        "mark-go" => if let Some(u) = with(|a| a.marks.get(n as usize).map(|b| b.url.clone())) { go(&u); },
        "mark-tab" => if let Some(u) = with(|a| a.marks.get(n as usize).map(|b| b.url.clone())) { new_tab("", false, true); go(&u); },
        "mark-folder" => if let Some(f) = with(|a| a.marks.get(n as usize).and_then(|b| b.folder.split(" / ").next().map(String::from))) { marks_menu(folder(&f)); },
        "mark-more" => { let v = with(|a| { let s = a.bar_shown; a.bar().into_iter().skip(s).map(|e| if e.folder { (format!("{}  ›", e.name), Pick::Folder(e.name)) } else { (App::name(&a.marks[e.id]), Pick::Mark(e.id)) }).collect() }); marks_menu(v); }
        "mark-menu" => match win::menu(&["Otwórz w nowej karcie".into(), "Na początek paska".into(), String::new(), "Usuń".into()]) { 1 => act("mark-tab", n), 2 => act("mark-first", n), 4 => act("mark-del", n), _ => {} },
        "mark-first" => { with(|a| if (n as usize) < a.marks.len() { let mut b = a.marks.remove(n as usize); b.folder.clear(); a.marks.insert(0, b); }); save_marks(); }
        "mark-del" => { with(|a| if (n as usize) < a.marks.len() { a.marks.remove(n as usize); }); save_marks(); }
        "marks-edge" => import_marks(marks::from_edge()),
        "marks-html" => if let Some(p) = win::pick_file("Wybierz plik z zakładkami", "Plik HTML", "*.html;*.htm") {
            import_marks(std::fs::read(p).map_err(|_| "Nie można odczytać pliku.".to_string()).map(|b| marks::from_html(&String::from_utf8_lossy(&b))).and_then(|v| if v.is_empty() { Err("W tym pliku nie ma zakładek.".into()) } else { Ok(v) }));
        },
        "shield" => {
            let h = with(|a| { let h = a.cur().and_then(|t| host(&t.url))?; match a.set.shield_off.iter().position(|x| *x == h) { Some(i) => { a.set.shield_off.remove(i); } None => a.set.shield_off.push(h.clone()) } a.sig += 1; a.dirty = true; Some((a.shield(&format!("https://{h}")), h)) });
            if let Some((on, h)) = h { note(&format!("Osłona {} dla {h}.", if on { "włączona" } else { "wyłączona" })); web::shield(); if view != 0 { web::tell(view, "reload"); } }
            refresh();
        }
        "lists" => { note("Pobieram listy..."); start_ads(true); }
        "forget" => {
            // Bez silnika nie ma kto czyścić, więc najpierw wstaje.
            web::warm();
            if web::running() { web::forget(); note("Ciasteczka i dane stron usunięte. Otwarte strony wylogują się po odświeżeniu."); }
        }
        "keep" => {
            let r = with(|a| {
                let h = a.cur().and_then(|t| host(&t.url))?;
                let on = match a.set.keep.iter().position(|x| *x == h) { Some(i) => { a.set.keep.remove(i); false } None => { a.set.keep.push(h.clone()); true } };
                a.sig += 1;
                a.dirty = true;
                Some((h, on))
            });
            note(&match r { Some((h, true)) => format!("Dane strony {h} zostaną po czyszczeniu."), Some((h, false)) => format!("Dane strony {h} będą czyszczone."), None => "Najpierw otwórz stronę, którą chcesz zachować.".into() });
            show_prefs();
        }
        "http-forget" => { with(|a| { a.set.http_ok.clear(); a.http_once.clear(); a.dirty = true; }); web::rules(); show_prefs(); note("Zgody na nieszyfrowane strony cofnięte."); }
        "fill" => if view != 0 {
            // Kolejne kliknięcia wybierają następny zapisany login dla tej strony.
            let l = with(|a| { let o = a.cur().and_then(|t| vault::origin(&t.url))?; let v = a.vault.for_origin(&o); if v.is_empty() { return None; } let l = v[a.sig as usize % v.len()].clone(); a.sig += 1; Some(l) });
            if let Some(l) = l { web::run(view, &vault::fill_script(&l)); note(&format!("Wstawiam login {}.", l.user)); }
        },
        "vault-close" => close_vault("Sejf zamknięty."),
        "import" if with(|a| a.vault.closed()) => note(CLOSED),
        "import" => if let Some(p) = win::pick_file("Wybierz plik haseł wyeksportowany z Edge", "Plik CSV", "*.csv") {
            let r = std::fs::read(&p).map_err(|_| "Nie można odczytać pliku.").and_then(|mut b| { let mut t = String::from_utf8_lossy(&b).into_owned(); let r = vault::parse_csv(&t); zeroize::Zeroize::zeroize(&mut b); zeroize::Zeroize::zeroize(&mut t); r });
            match r {
                Ok((v, skip)) => { let (x, y, ok) = with(|a| { let (x, y) = a.vault.merge(v); let ok = a.vault.save(); if ok { a.csv = Some(p); } a.sig += 1; (x, y, ok) });
                    note(&if ok { format!("Dodane: {x}, zmienione: {y}, pominięte: {skip}. Usuń teraz plik CSV.") } else { "Nie udało się zapisać sejfu.".into() }); }
                Err(e) => note(e),
            }
            show_passwords();
        },
        "csv-del" => { if let Some(p) = with(|a| a.csv.take()) { note(if std::fs::remove_file(&p).is_ok() { "Plik CSV usunięty." } else { "Nie udało się usunąć pliku CSV. Usuń go ręcznie." }); } show_passwords(); }
        "copy-user" => if let Some(t) = with(|a| a.vault.items.get(n as usize).map(|l| l.user.clone())) { win::copy_secret(&t); note("Skopiowano login."); },
        "copy-pass" => if let Some(l) = with(|a| a.vault.items.get(n as usize).cloned()) { let s = win::copy_secret(&l.pass); note("Skopiowano hasło. Schowek wyczyści się za 30 sekund."); Timer::single_shot(Duration::from_secs(30), move || win::clear_clipboard(s)); },
        "pass-del" => { with(|a| { if (n as usize) < a.vault.items.len() { a.vault.items.remove(n as usize); a.vault.save(); a.sig += 1; } }); show_passwords(); }
        "hist-clear" => { with(|a| { a.history.clear(); a.visited = true; a.save(); }); show_history(); }
        "dl-dir" => { let p = std::env::var("USERPROFILE").unwrap_or_default() + "\\Downloads"; win::shell("explorer.exe", &format!("\"{p}\"")); }
        "dl-show" => if let Some(p) = with(|a| a.downloads.iter().find(|d| d.id == n).map(|d| d.path.clone())) { win::shell("explorer.exe", &format!("/select,\"{}\"", p.display())); },
        "dl-stop" => if let Some(o) = with(|a| a.downloads.iter().find(|d| d.id == n).map(|d| d.op)) { web::tell(o, "dl-stop"); },
        "g-client" => if let Some(p) = win::pick_file("Wybierz plik klienta OAuth z Google Cloud", "Plik JSON", "*.json") {
            match std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|t| sync::read_client(&t)) {
                Ok((i, s)) => { with(|a| { a.account.client_id = i; a.account.client_secret = s; a.save_account(); }); note("Klient Google zapisany."); }
                Err(e) => note(&e),
            }
            show_prefs();
        },
        "g-link" => {
            let (i, s) = with(|a| (a.account.client_id.clone(), a.account.client_secret.clone()));
            note("Dokończ logowanie w swojej domyślnej przeglądarce.");
            background(move || sync::link(&sync::Api::default(), &i, &s, |u| win::shell(u, ""), Duration::from_secs(240)), |(r, m)| { with(|a| { a.account.refresh = r; a.account.email = m; a.save_account(); }); "Połączono z Google.".into() });
        }
        "g-unlink" => { with(|a| { a.account.refresh.clear(); a.account.email.clear(); a.save_account(); }); show_prefs(); note("Odłączono. Kopia na Dysku Google została."); }
        "g-push" => push(),
        "g-pull" if with(|a| a.vault.closed()) => note(CLOSED),
        "g-pull" => { let c = with(|a| a.account.clone()); background(move || sync::pull(&sync::Api::default(), &c), restore); }
        _ => {}
    }
}

/// Co 5 sekund: pamięć, zegar, usypianie kart, zapis i kopia.
fn tick() {
    let Some(u) = ui() else { return };
    let (c, d) = win::clock();
    if u.get_clock() != c.as_str() { u.set_clock(c.into()); u.set_date(d.into()); }
    if !u.window().is_minimized() {
        let mut p = web::pids();
        p.push(std::process::id());
        u.set_memory(format!("{} MB", win::memory(&p)).into());
    }
    remember_view();
    if with(|a| a.vault.idle()) { close_vault("Sejf zamknął się po 5 minutach bez używania."); }
    let idle = with(|a| {
        if a.dirty { a.save(); }
        let Some(s) = a.set.sleep_secs(win::ram_used()) else { return vec![] };
        let act = a.active;
        // Uśpiona karta oddaje całą pamięć i wczytuje się od nowa. Prywatnej nie ruszamy, bo straciłaby sesję.
        a.tabs.iter_mut().filter(|t| t.id != act && t.view != 0 && !t.private && !t.pinned && !t.audio && !t.loading && t.used.elapsed().as_secs() >= s).map(|t| { t.opening = false; std::mem::take(&mut t.view) }).collect::<Vec<_>>()
    });
    if !idle.is_empty() { refresh(); }
    for v in idle { web::tell(v, "destroy"); }
    if with(|a| !a.busy && !a.vault.closed() && !a.account.refresh.is_empty() && a.sig != a.synced && now() - a.account.last > 600) { push(); }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    gpu::select()?;
    let u = Main::new()?;
    let set: Settings = store::load("ustawienia.json").unwrap_or_default();
    let model = Rc::new(VecModel::default());
    u.set_tabs(model.clone().into());
    APP.with(|a| *a.borrow_mut() = Some(App { ui: u.as_weak(), tabs: vec![], active: 0, next: 0, closed: vec![], model, gpu_on: set.gpu, set,
        marks: store::load("zakladki.json").unwrap_or_else(default_bookmarks), history: store::load("historia.json").unwrap_or_default(), dirty: false, visited: false, vault: Vault::load(), account: sync::Account::load(),
        busy: false, csv: None, find_pass: String::new(), find_hist: String::new(), find_mark: String::new(), bar_shown: 0, bar_width: 0, icons: Default::default(), icon_sums: Default::default(), downloads: vec![], sig: 0, http_once: vec![], finding: 0, synced: 0, rect: RECT::default(), queued: false }));
    u.set_version(format!("Majestic {} (prototyp). Silnik stron: Ladybird 2026.53.1. Interfejs: Slint. Osłona: adblock-rust i listy Brave, EasyList oraz uBlock Origin.", env!("CARGO_PKG_VERSION")).into());
    u.on_act(|a, n| act(&a, n));
    u.on_go(|s| go(&s));
    u.on_typed(|s| { let h = with(|a| a.hints(&s)); if let Some(u) = ui() { u.set_hints(list(h)); } });
    u.on_find(|s| find_text(&s));
    u.on_layout(layout);
    u.on_set_pref(|k, v| pref(&k, v));
    u.on_open_vault(|p| open_vault(&p));
    u.on_set_pin(|p| set_pin(&p));
    u.on_filter_passwords(|s| { with(|a| { a.vault.touch(); a.find_pass = s.into(); }); show_passwords(); });
    u.on_filter_marks(|s| { with(|a| a.find_mark = s.into()); show_marks(); });
    u.on_filter_history(|s| { with(|a| a.find_hist = s.into()); show_history(); });
    u.on_add_password(|n, p| { let ok = with(|a| { let Some(o) = a.cur().and_then(|t| vault::origin(&t.url)) else { return false }; a.vault.merge(vec![vault::Login { origin: o, user: n.into(), pass: p.into() }]); a.sig += 1; a.vault.save() }); note(if ok { "Zapisano w sejfie." } else { "Nie udało się zapisać." }); show_passwords(); });
    u.on_create_account(|n, p| { if with(|a| a.vault.closed()) { note(CLOSED); return false; } let ok = with(|a| { a.account.nick = n.trim().into(); a.account.pass = p.into(); a.save_account() }); if !ok { with(|a| a.account = sync::Account::load()); } show_prefs(); note(if ok { "Konto Majestic gotowe." } else { "Nie udało się zapisać konta." }); ok });
    u.on_key(|k, c, s, al| {
        let k = match k.chars().next() { Some('\t') | Some('\u{19}') => "tab".into(), Some('\u{f708}') => "f5".into(), Some('\u{f70e}') => "f11".into(), Some('\u{f706}') => "f3".into(), Some('\u{f702}') => "left".into(), Some('\u{f703}') => "right".into(), _ => k.to_lowercase() };
        match shortcut(&k, c, s, al) { Some((a, n)) => { Timer::single_shot(Duration::ZERO, move || act(a, n)); true } None => false }
    });
    u.window().on_close_requested(|| { with(|a| a.save()); win::vanish(); let _ = slint::quit_event_loop(); slint::CloseRequestResponse::KeepWindowShown });
    show_marks(); show_prefs(); tick();
    // Okno już istnieje, ale jeszcze się nie pokazało. Silnik wstaje, gdy karta kończy przygotowania.
    let _ = u.window().set_rendering_notifier(|s, _| if matches!(s, slint::RenderingState::RenderingSetup) {
        if let Some(h) = ui().and_then(|u| hwnd(&u)) { win::found(h); web::warm(); }
        gpu::wait();
    });
    u.show()?;
    Timer::single_shot(Duration::ZERO, start);
    let t = Timer::default();
    t.start(TimerMode::Repeated, Duration::from_secs(5), tick);
    slint::run_event_loop()?;
    web::stop();
    store::flush();
    // Bez zwalniania okna i karty: DirectX przerywa program wyjątkiem, gdy karta jeszcze używa zwalnianego bufora.
    std::process::exit(0)
}
/// Zapisuje wszystko, co potrzebne do wznowienia.
pub fn remember() {
    with(|a| a.save());
    remember_view();
}
/// Karta na wierzchu i rozmiar okna. Bez zmian niczego nie zapisuje na dysku.
fn remember_view() {
    let max = ui().is_some_and(|u| u.window().is_maximized());
    with(|a| {
        // Przed wczytaniem poprzedniej sesji nie ma czego pamiętać.
        if a.tabs.is_empty() { return; }
        // Numer wśród zapisanych kart, czyli bez prywatnych i pustych.
        let active = a.tabs.iter().filter(|t| !t.private && !t.url.is_empty()).position(|t| t.id == a.active);
        wake::save(wake::Last { active, max });
    });
}
/// Adresy z drugiego uruchomienia programu.
pub fn outside(urls: &[String]) {
    new_tab("", false, true);
    let mut u = urls.iter();
    if let Some(a) = u.next() { go(a); }
    for a in u { if let Some(a) = address(a, 0) { new_tab(&a, false, false); } }
}
fn hwnd(u: &Main) -> Option<HWND> {
    let h = u.window().window_handle();
    match h.window_handle().ok()?.as_raw() { RawWindowHandle::Win32(w) => Some(HWND(w.hwnd.get() as *mut _)), _ => None }
}
fn start() {
    let Some(u) = ui() else { return };
    let Some(h) = hwnd(&u) else { Timer::single_shot(Duration::from_millis(5), start); return };
    win::frame(h);
    win::dark_menus();
    layout();
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with('-')).collect();
    let last = wake::last();
    let pins: Vec<String> = store::load("przypiete.json").unwrap_or_default();
    let old: Vec<String> = if last.is_some() || with(|a| a.set.restore) { store::load("karty.json").unwrap_or_default() } else { pins.clone() };
    let ids: Vec<i32> = old.iter().map(|t| new_tab(t, false, false)).collect();
    // Gdy karty zapisała starsza wersja, mogą się nie zgadzać z przypiętymi. Wtedy zostają zwykłe.
    let n = old.iter().zip(&pins).take_while(|(a, b)| a == b).count();
    with(|a| for t in a.tabs.iter_mut().take(n) { t.pinned = true; });
    if last.as_ref().is_some_and(|l| l.max) { u.window().set_maximized(true); Timer::single_shot(Duration::from_millis(50), layout); }
    match last.and_then(|l| ids.get(l.active?).copied()) {
        Some(id) => activate(id),
        None => outside(&args),
    }
    wake::watch();
    if with(|a| a.set.ads) { start_ads(false); }
    crate::crl::start();
    // Silnik wstaje w tle chwilę po oknie, więc pierwsza strona na niego nie czeka.
    Timer::single_shot(Duration::from_millis(400), web::warm);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_address() {
        for (i, o) in [("example.com", "https://example.com"), ("example.com/a?b=1", "https://example.com/a?b=1"), ("localhost:3000", "http://localhost:3000"), ("192.168.1.1", "http://192.168.1.1"),
            ("https://x.pl", "https://x.pl"), ("about:version", "about:version"), ("jak zrobić ciasto", "https://www.google.com/search?q=jak+zrobi%C4%87+ciasto"), ("3.14", "https://www.google.com/search?q=3.14"),
            ("javascript:alert(1)", "https://www.google.com/search?q=javascript%3Aalert%281%29"), ("a.b", "https://www.google.com/search?q=a.b")] { assert_eq!(address(i, 0).unwrap(), o, "{i}"); }
        assert_eq!(address("  ", 0), None);
        for (i, o) in [("!yt kot w butach", "https://www.youtube.com/results?search_query=kot+w+butach"), ("kot !YT", "https://www.youtube.com/results?search_query=kot"), ("!tl good morning", "https://translate.google.com/?sl=auto&tl=pl&text=good+morning"),
            ("!yt", "https://www.youtube.com/"), ("!nieznany kot", "https://www.google.com/search?q=%21nieznany+kot"), ("hej!", "https://www.google.com/search?q=hej%21")] { assert_eq!(address(i, 0).unwrap(), o, "{i}"); }
        assert!(BANGS.iter().enumerate().all(|(i, b)| url::Url::parse(b.2).is_ok() && !BANGS[..i].iter().any(|c| c.0 == b.0)));
        assert_eq!((bang_hints("!w").len(), bang_hints("!yt kot")[0].a.as_str(), bang_hints("!").len()), (2, "YouTube: kot", BANGS.len()));
        assert!(address("kot", 1).unwrap().starts_with("https://search.brave.com/search?q=kot"));
    }
    #[test]
    fn typed_domain_asks_before_plain_http() {
        assert_eq!(asked(" a.pl/x ", "https://a.pl/x", true), "http://a.pl/x");
        assert_eq!(asked("a.pl", "https://a.pl", false), "https://a.pl");
        for u in ["https://a.pl", "http://a.pl"] { assert_eq!(asked(u, u, true), u); }
        assert_eq!(asked("kot", "https://www.google.com/search?q=kot", true), "https://www.google.com/search?q=kot");
    }
    #[test]
    fn shortcuts() {
        assert_eq!(shortcut("t", true, false, false), Some(("new", 0)));
        assert_eq!(shortcut("3", true, false, false), Some(("nth", 3)));
        // AltGr to Ctrl+Alt: polskie znaki nie mogą uruchamiać skrótów.
        assert_eq!(shortcut("l", true, false, true), None);
        assert_eq!((shortcut("f", true, false, false), shortcut("f3", false, true, false)), (Some(("find", 0)), Some(("find-step", -1))));
        assert_eq!(shortcut("t", false, false, false), None);
    }
}
