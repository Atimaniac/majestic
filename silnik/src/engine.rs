//! Rozmowa z Hubem: polecenia Majestic zamienia na wiadomości, a wiadomości Huba na zdarzenia dla Majestic.
use crate::{dialogs, emit, hub, types::*, window};
use libcore_rust::anonymous_buffer::AnonymousBuffer;
use libipc_rust::{Arrival, Connection, Decode, DecodeError, Decoder, ChannelEnd, DispatchError, DispatchStatus, Dispatcher, Encode, EncodeError, Encoder, Endpoint, EndpointMessage, MessageHeader, ReplyTo, SyncMessage, transport::OutgoingPayload, transport_windows::{DescriptorKind, OwnedDescriptor, ReceivedMessage}, wire::{ABANDONED_REQUEST_MESSAGE_ID, ByteString, EncodedMessage, File, Utf8String, Utf16String}};
use serde_json::{Value, json};
use std::{collections::{HashMap, HashSet}, os::windows::io::IntoRawHandle, path::Path, sync::Arc};

include!(concat!(env!("OUT_DIR"), "/protocol.rs"));
const HOST: u64 = 1;

/// Praca dla głównego wątku.
pub enum Call { Arrived(Arrival), Command(Value), Key(KeyEvent), Mouse(MouseEvent), Focus(bool), Do(Box<dyn FnOnce(&mut Engine) + Send>), Quit }

pub struct Client;
impl Endpoint for Client {
    const MAGIC: u32 = client::MAGIC;
    type End = ChannelEnd<{ client::MAGIC }>;
    type Message = ReceivedMessage;
    type Handler = Engine;
    fn decode(m: ReceivedMessage) -> Result<Self::Message, DecodeError> { Ok(m) }
    fn handle(e: &mut Engine, mut m: Self::Message, _: ReplyTo) -> Result<Option<EncodedMessage>, DispatchError> {
        let a = std::mem::take(&mut m.attachments);
        let mut d = Decoder::new(m.bytes(), a);
        let h: MessageHeader = d.decode()?;
        let to = To { id: h.message_id, request: h.request_id };
        // Jedna niezrozumiała wiadomość nie powinna zabierać użytkownikowi wszystkich kart.
        if let Err(x) = e.receive(to, &mut d) {
            eprintln!("Majestic: wiadomość Huba {} jest niezrozumiała: {x:?}", to.id);
            e.abandon(to);
        }
        Ok(None)
    }
    fn peer_disconnected(_: &mut Engine) {
        emit(json!({"e": "end"}));
        std::process::exit(1);
    }
}
pub struct Server;
impl Endpoint for Server {
    const MAGIC: u32 = server::MAGIC;
    type End = ChannelEnd<{ server::MAGIC }>;
    type Message = ();
    type Handler = ();
    fn decode(_: ReceivedMessage) -> Result<(), DecodeError> { Ok(()) }
    fn handle(_: &mut (), _: (), _: ReplyTo) -> Result<Option<EncodedMessage>, DispatchError> { Ok(None) }
    fn peer_disconnected(_: &mut ()) {}
}

/// Dokąd wysłać odpowiedź na pytanie Huba: numer wiadomości i numer pytania (0, gdy Hub na nic nie czeka).
#[derive(Clone, Copy)]
pub struct To { id: i32, request: u64 }

/// Pytanie, na które Hub odpowiada. Odpowiedź ma numer o jeden większy.
struct Ask<T, const ID: i32>(Fields, std::marker::PhantomData<T>);
type Fields = Box<dyn Fn(&mut Encoder) -> Result<(), EncodeError> + Send>;
impl<T, const ID: i32> Encode for Ask<T, ID> { fn encode(&self, e: &mut Encoder) -> Result<(), EncodeError> { (self.0)(e) } }
impl<T: Decode + 'static, const ID: i32> EndpointMessage for Ask<T, ID> {
    const ENDPOINT_MAGIC: u32 = server::MAGIC;
    const MESSAGE_ID: i32 = ID;
    type Endpoint = Server;
}
struct Answer<T, const ID: i32>(T);
impl<T, const ID: i32> Encode for Answer<T, ID> { fn encode(&self, _: &mut Encoder) -> Result<(), EncodeError> { Ok(()) } }
impl<T: Decode, const ID: i32> Decode for Answer<T, ID> {
    const MIN_ENCODED_SIZE: usize = 0;
    fn decode(d: &mut Decoder<'_>) -> Res<Self> { d.decode().map(Self) }
}
impl<T: Decode + 'static, const ID: i32> EndpointMessage for Answer<T, ID> {
    const ENDPOINT_MAGIC: u32 = server::MAGIC;
    const MESSAGE_ID: i32 = ID + 1;
    type Endpoint = Server;
}
impl<T: Decode + 'static, const ID: i32> SyncMessage for Ask<T, ID> { type Response = Answer<T, ID>; }
/// Odpowiedź, której treść pomijamy.
struct Any;
impl Decode for Any { const MIN_ENCODED_SIZE: usize = 0; fn decode(_: &mut Decoder<'_>) -> Res<Self> { Ok(Self) } }

macro_rules! post { ($e:expr, $id:ident $(, $v:expr)*) => { $e.post(server::$id, |_e| { $(_e.encode(&$v)?;)* Ok(()) }) } }
macro_rules! reply { ($e:expr, $to:expr $(, $v:expr)*) => { $e.reply($to, |_e| { $(_e.encode(&$v)?;)* Ok(()) }) } }

/// Bufory klatek jednej karty bez karty graficznej (odpowiednik WebView::PageBackingStores).
#[derive(Default)]
struct Stores { front: Option<Frame>, others: Vec<Frame>, usable: bool, backup: Option<Frame>, refused: bool }
struct Frame { id: i32, size: Size, image: Bitmap }
impl Stores {
    fn frames(ids: Vec<i32>, l: Vec<Image>) -> Option<Vec<Frame>> {
        if ids.len() != l.len() { return None; }
        ids.into_iter().zip(l).map(|(id, i)| Some(Frame { id, size: Size::default(), image: i.0? })).collect()
    }
    /// Pierwszy bufor staje się przednim. Dotychczasowy obraz zostaje na ekranie do czasu nowej klatki.
    fn install(&mut self, l: Option<Vec<Frame>>) -> bool {
        let Some(mut l) = l.filter(|l| !l.is_empty()) else { self.refused = true; return false };
        self.refused = false;
        self.keep();
        self.front = Some(l.remove(0));
        self.others = l;
        true
    }
    fn add(&mut self, l: Option<Vec<Frame>>) { if !self.refused { self.others.extend(l.unwrap_or_default()); } }
    fn retire(&mut self, ids: &[i32]) {
        if self.refused { return; }
        self.others.retain(|f| !ids.contains(&f.id));
        if self.front.as_ref().is_some_and(|f| ids.contains(&f.id)) { self.front = None; self.usable = false; }
    }
    /// Zwraca bufor, do którego kompozytor może znowu malować.
    fn present(&mut self, id: i32, size: Size) -> i32 {
        let Some(i) = self.others.iter().position(|f| f.id == id).filter(|_| !self.refused) else { return id };
        self.others[i].size = size;
        self.usable = true;
        self.backup = None;
        match &mut self.front {
            Some(f) => { std::mem::swap(f, &mut self.others[i]); self.others[i].id }
            None => { self.front = Some(self.others.remove(i)); -1 }
        }
    }
    fn keep(&mut self) { if self.usable { self.backup = self.front.take(); self.usable = false; } }
    fn clear(&mut self) { self.front = None; self.others.clear(); self.usable = false; }
    fn shown(&self) -> Option<&Frame> { if self.usable { self.front.as_ref() } else { self.backup.as_ref() } }
}

pub struct Engine {
    hub: Arc<Connection<Client, Server>>,
    inbox: Option<Dispatcher<Client, Server>>,
    light: AnonymousBuffer,
    dark_theme: AnonymousBuffer,
    size: Size,
    ratio: f64,
    dark: bool,
    shown: u64,
    next_input: u64,
    change: u64,
    stores: HashMap<u64, Stores>,
    muted: HashSet<u64>,
}
impl Engine {
    pub fn connect(dir: &Path, mut args: Vec<String>, key: Option<&[u8; 32]>) -> Result<Self, String> {
        args.push(format!("--ui-info={}", ui_info().map_err(|e| format!("{e:?}"))?));
        args.push(format!("--ui-pid={}", std::process::id()));
        let theme = |n: &str| ["../share/Lagom/themes", "share/Lagom/themes", "themes"].iter().find_map(|d| theme(&dir.join(d).join(n)).ok()).ok_or("Brak plików motywu Ladybirda.");
        let (light, dark_theme) = (theme("Default.ini")?, theme("Dark.ini")?);
        let t = hub::spawn(dir, &args, key).map_err(|e| format!("Silnik nie wstał: {e}"))?;
        let (hub, inbox) = Connection::new(t, |a| crate::call(Call::Arrived(a)));
        let e = Self { hub, inbox: Some(inbox), light, dark_theme, size: Size { w: 1200, h: 800 }, ratio: 1.0, dark: false, shown: 0, next_input: 1, change: 1, stores: HashMap::new(), muted: HashSet::new() };
        e.ask::<Any, { server::INITIALIZE }>(Box::new(|_| Ok(()))).ok_or("Hub nie przyjął połączenia")?;
        post!(e, UI_DID_START);
        post!(e, PAGE_HOST_CREATE, HOST);
        Ok(e)
    }
    fn ask<T: Decode + 'static, const ID: i32>(&self, f: Fields) -> Option<T> {
        self.hub.request(Ask::<T, ID>(f, std::marker::PhantomData)).inspect_err(|e| eprintln!("Majestic: Hub nie odpowiedział: {e:?}")).ok().map(|a| a.0)
    }
    pub fn post(&self, id: i32, f: impl FnOnce(&mut Encoder) -> Result<(), EncodeError>) {
        self.send(MessageHeader { endpoint_magic: server::MAGIC, message_id: id, request_id: 0 }, f);
    }
    /// Odpowiedź na pytanie Huba ma numer o jeden większy niż pytanie.
    pub fn reply(&self, to: To, f: impl FnOnce(&mut Encoder) -> Result<(), EncodeError>) {
        if !self.send(MessageHeader { endpoint_magic: client::MAGIC, message_id: to.id + 1, request_id: to.request }, f) { self.abandon(to); }
    }
    /// Mówi Hubowi, że odpowiedzi nie będzie. Bez tego strona czekałaby na nią bez końca.
    fn abandon(&self, to: To) {
        if to.request != 0 { self.send(MessageHeader { endpoint_magic: client::MAGIC, message_id: ABANDONED_REQUEST_MESSAGE_ID, request_id: to.request }, |_| Ok(())); }
    }
    fn send(&self, h: MessageHeader, f: impl FnOnce(&mut Encoder) -> Result<(), EncodeError>) -> bool {
        let mut e = Encoder::new();
        if let Err(x) = e.encode(&h).and_then(|_| f(&mut e)) { eprintln!("Majestic: nie udało się zapisać wiadomości {}: {x:?}", h.message_id); return false; }
        let (b, a) = e.finish();
        let _ = self.hub.post_encoded(OutgoingPayload::Owned(b), a);
        true
    }
    /// Wykonuje pracę z kolejki. Fałsz kończy program.
    pub fn take(&mut self, c: Call) -> bool {
        match c {
            Call::Arrived(a) => if let Some(mut i) = self.inbox.take() {
                if i.dispatch(a, self) == DispatchStatus::Closed { return false; }
                self.inbox = Some(i);
            },
            Call::Command(v) => return self.command(&v),
            Call::Key(k) => if self.shown != 0 { let n = self.input(); post!(self, VIEW_ENQUEUE_KEY_EVENT, self.shown, n, k); },
            Call::Mouse(m) => if self.shown != 0 { let n = self.input(); post!(self, VIEW_ENQUEUE_MOUSE_EVENT, self.shown, n, m); },
            Call::Focus(on) => if self.shown != 0 { post!(self, VIEW_SET_HAS_SYSTEM_FOCUS, self.shown, on); },
            Call::Do(f) => f(self),
            Call::Quit => return false,
        }
        true
    }
    fn input(&mut self) -> u64 { self.next_input += 1; self.next_input - 1 }
    fn theme(&self) -> &AnonymousBuffer { if self.dark { &self.dark_theme } else { &self.light } }
    fn draw(&self, v: u64, damage: Rect) {
        if v != self.shown { return; }
        if let Some(f) = self.stores.get(&v).and_then(Stores::shown) { window::SCREEN.update(&f.image, f.size, damage); }
    }
    fn viewport(&self, v: u64) { post!(self, VIEW_SET_VIEWPORT, v, self.size, self.ratio); }

    fn command(&mut self, o: &Value) -> bool {
        let v = o["v"].as_u64().unwrap_or(0);
        let int = |k: &str| o[k].as_i64().unwrap_or(0) as i32;
        let on = |k: &str| o[k].as_bool().unwrap_or(false);
        let url = || o["url"].as_str().and_then(parse);
        match o["c"].as_str().unwrap_or("") {
            "new" => {
                let (private, ratio, hz, dark) = (on("private") as u8, self.ratio, o["hz"].as_f64().unwrap_or(60.0), self.dark);
                let theme = match libcore_rust::anonymous_buffer::duplicate_anonymous_buffer(self.theme()) { Ok(t) => t, Err(e) => { eprintln!("Majestic: motyw: {e}"); AnonymousBuffer::empty() } };
                // Hub::NewViewRequest w kolejności pól: puste są ekran, zakres jasności, układ ekranów i karta nadrzędna.
                let id = self.ask::<u64, { server::CREATE_VIEW }>(Box::new(move |e| {
                    e.encode(&private)?; e.encode(&ratio)?; e.encode(&hz)?; e.encode(&None::<u64>)?; e.encode(&None::<f32>)?; e.encode(&theme)?;
                    e.encode(&false)?; e.encode(&None::<u64>)?; e.encode(&Some(HOST))?; e.encode(&dark)?; e.encode(&true)
                })).unwrap_or(0);
                emit(json!({"e": "new", "v": id, "tab": int("tab")}));
                if id == 0 { return true; }
                self.viewport(id);
                if let Some(u) = url() { self.load(id, u); }
            }
            "load" => if let Some(u) = url() { self.load(v, u); },
            "show" => {
                if self.shown != 0 && self.shown != v {
                    post!(self, VIEW_SET_HAS_SYSTEM_FOCUS, self.shown, false);
                    post!(self, VIEW_SET_CURRENT_TAB_OF_WINDOW, self.shown, false);
                    post!(self, VIEW_SET_SYSTEM_VISIBILITY_STATE, self.shown, 1u8);
                }
                self.shown = v;
                if v != 0 {
                    self.viewport(v);
                    post!(self, VIEW_SET_CURRENT_TAB_OF_WINDOW, v, true);
                    post!(self, VIEW_SET_SYSTEM_VISIBILITY_STATE, v, 0u8);
                    post!(self, VIEW_SET_WANTS_FRAME_NOTIFICATIONS, v, false);
                    post!(self, PAGE_HOST_SHOW_VIEW, HOST, Some(v));
                    post!(self, ACTIVE_VIEW_CHANGED, Some(v));
                    self.draw(v, Rect { x: 0, y: 0, w: self.size.w, h: self.size.h });
                } else {
                    post!(self, PAGE_HOST_SHOW_VIEW, HOST, None::<u64>);
                }
                window::show(v != 0);
            }
            "rect" => {
                self.size = Size { w: int("w").max(1), h: int("h").max(1) };
                self.ratio = o["dpr"].as_f64().unwrap_or(1.0);
                window::place(int("x"), int("y"), self.size);
                if self.shown != 0 { self.viewport(self.shown); }
            }
            "dark" => { self.dark = on("on"); if v != 0 { post!(self, VIEW_SET_SYSTEM_THEME, v, *self.theme()); } }
            "focus" => window::focus(),
            "reload" => post!(self, VIEW_RELOAD, v, on("hard")),
            "stop" => post!(self, VIEW_STOP_LOADING, v),
            "go" => post!(self, VIEW_TRAVERSE_THE_HISTORY_BY_DELTA, v, int("n")),
            "zoom" => match int("n") { 0 => post!(self, VIEW_RESET_ZOOM, v), 1.. => post!(self, VIEW_ZOOM_IN, v), _ => post!(self, VIEW_ZOOM_OUT, v) },
            // Bez rozróżniania wielkości liter. Pusty tekst kończy szukanie i zdejmuje podświetlenie.
            "find" => match o["q"].as_str().unwrap_or("") { "" => post!(self, VIEW_FIND_IN_PAGE_END, v), q => post!(self, VIEW_FIND_IN_PAGE, v, Utf16String::from(q), 0i32) },
            "find-step" => if int("n") < 0 { post!(self, VIEW_FIND_IN_PAGE_PREVIOUS_MATCH, v) } else { post!(self, VIEW_FIND_IN_PAGE_NEXT_MATCH, v) },
            // Hub umie tylko przełączać, więc pamiętamy, które strony są ciche.
            "mute" => if on("on") != self.muted.contains(&v) {
                if on("on") { self.muted.insert(v); } else { self.muted.remove(&v); }
                post!(self, VIEW_TOGGLE_PAGE_MUTE_STATE, v);
            },
            "unfull" => post!(self, VIEW_EXIT_FULLSCREEN, v),
            // Obsługę „majestic-js” dodaje do Huba ladybird.patch.
            "js" => post!(self, VIEW_DEBUG_REQUEST, v, *"majestic-js", *o["js"].as_str().unwrap_or("")),
            "set" => { post!(self, UPDATE_SETTINGS, self.change, o["s"].to_string()); self.change += 1; }
            "dl-stop" => post!(self, CANCEL_DOWNLOAD, v),
            "destroy" => {
                if self.shown == v { self.shown = 0; post!(self, PAGE_HOST_SHOW_VIEW, HOST, None::<u64>); }
                post!(self, DESTROY_VIEW, v);
                self.stores.remove(&v);
                self.muted.remove(&v);
            }
            "pids" => {
                let mut l: Vec<i32> = self.ask::<Vec<Process>, { server::PROCESS_SNAPSHOTS }>(Box::new(|_| Ok(()))).unwrap_or_default().iter().map(|p| p.pid).collect();
                l.push(std::process::id() as i32);
                emit(json!({"e": "pids", "v": 0, "p": l}));
            }
            "quit" => return false,
            _ => {}
        }
        true
    }
    fn load(&self, v: u64, u: Url) { post!(self, VIEW_LOAD, v, u, 0u8); }

    fn state(&self, v: u64, s: ViewState) {
        emit(json!({"e": "state", "v": v, "url": s.url.0, "title": s.title.to_string_lossy(), "loading": s.loading, "back": s.back, "fwd": s.fwd, "audio": s.indicators.contains(&PLAYING_AUDIO), "zoom": s.zoom, "blocked": s.blocking.resources.len()}));
    }
    fn receive(&mut self, to: To, d: &mut Decoder<'_>) -> Res<()> {
        use client::*;
        let id = to.id;
        let open = |u: &Url, active: bool, private: bool| emit(json!({"e": "open", "v": 0, "url": u.0, "active": active, "private": private}));
        let simple = |e: &str, v: u64| emit(json!({"e": e, "v": v}));
        match id {
            // Stan strony
            VIEW_STATE_CHANGED => { let v = d.decode()?; self.state(v, d.decode()?); }
            VIEW_TITLE_CHANGE => { let (v, t): (u64, Utf16String) = (d.decode()?, d.decode()?); emit(json!({"e": "title", "v": v, "title": t.to_string_lossy()})); }
            VIEW_URL_CHANGE => { let (v, u): (u64, Url) = (d.decode()?, d.decode()?); emit(json!({"e": "url", "v": v, "url": u.0})); }
            VIEW_NAVIGATION_LOAD_START => simple("start", d.decode()?),
            VIEW_LOAD_FINISH => simple("done", d.decode()?),
            VIEW_LINK_HOVER => { let (v, u): (u64, Url) = (d.decode()?, d.decode()?); emit(json!({"e": "hover", "v": v, "url": u.0})); }
            VIEW_LINK_UNHOVER => emit(json!({"e": "hover", "v": d.decode::<u64>()?, "url": ""})),
            VIEW_FAVICON_CHANGE => {
                use base64::Engine as _;
                let v: u64 = d.decode()?;
                let i = d.decode::<Option<Shared>>()?.and_then(|s| s.0).filter(|b| b.size.w <= 256 && b.size.h <= 256);
                emit(match i.and_then(|b| Some((b.size, b.rgba()?))) {
                    Some((s, px)) => json!({"e": "icon", "v": v, "w": s.w, "h": s.h, "px": base64::engine::general_purpose::STANDARD.encode(px)}),
                    None => json!({"e": "icon", "v": v}),
                });
            }
            VIEW_CONTENT_BLOCKING_CHANGE => { let (v, b): (u64, Blocking) = (d.decode()?, d.decode()?); emit(json!({"e": "blocked", "v": v, "n": b.resources.len()})); }
            VIEW_FIND_IN_PAGE => { let (v, i, all): (u64, u64, Option<u64>) = (d.decode()?, d.decode()?, d.decode()?); emit(json!({"e": "found", "v": v, "n": i, "all": all.map_or(-1, |n| n as i64)})); }
            VIEW_WEB_CONTENT_CRASHED => simple("crash", d.decode()?),
            VIEW_DID_PRESENT_FRAME_IN_REMOTE_LAYER => simple("frame", d.decode()?),
            VIEW_CLOSE => simple("close", d.decode()?),
            VIEW_ACTIVATE_TAB | VIEW_ACTIVATE_TAB_AND_WINDOW => simple("activate", d.decode()?),
            VIEW_FULLSCREEN_WINDOW | VIEW_EXIT_FULLSCREEN_WINDOW => {
                let (v, on) = (d.decode::<u64>()?, id == VIEW_FULLSCREEN_WINDOW);
                post!(self, VIEW_SET_IS_FULLSCREEN, v, !on as u8);
                emit(json!({"e": "full", "v": v, "on": on}));
            }

            // Nowe karty. ActivateTab: 0 to tak, 1 to nie.
            VIEW_OPEN_NEW_VIEW => {
                let (v, n, s, a): (u64, u64, ViewState, i32) = (d.decode()?, d.decode()?, d.decode()?, d.decode()?);
                emit(json!({"e": "popup", "v": v, "new": n, "active": a == 0}));
                post!(self, VIEW_SET_SYSTEM_THEME, n, *self.theme());
                self.viewport(n);
                post!(self, VIEW_SET_PAGE_HOST, n, Some(HOST));
                self.state(n, s);
            }
            APP_OPEN_VIEW_IN_NEW_TAB => {
                let (n, v, _, a): (u64, Option<u64>, u8, i32) = (d.decode()?, d.decode()?, d.decode()?, d.decode()?);
                emit(json!({"e": "popup", "v": v.unwrap_or(0), "new": n, "active": a == 0}));
                self.viewport(n);
                post!(self, VIEW_SET_PAGE_HOST, n, Some(HOST));
            }
            APP_OPEN_URL_IN_NEW_TAB => { let (u, a, _, p): (Url, i32, Option<u64>, u8) = (d.decode()?, d.decode()?, d.decode()?, d.decode()?); open(&u, a == 0, p == 1); }
            APP_OPEN_URL_IN_NEW_WINDOW => { let (u, p): (Url, u8) = (d.decode()?, d.decode()?); open(&u, true, p == 1); }
            APP_OPEN_NAVIGATION_IN_NEW_TAB | APP_OPEN_NAVIGATION_IN_NEW_WINDOW => {
                let (u, whole) = navigation(d)?;
                // Gdy opisu nie da się przejść, nie wiemy, czy karta była prywatna. Prywatna niczego nie zapisze.
                if !whole { open(&u, true, true); return Ok(()); }
                let a = if id == APP_OPEN_NAVIGATION_IN_NEW_TAB { let a: i32 = d.decode()?; d.decode::<Option<u64>>()?; a } else { 0 };
                open(&u, a == 0, d.decode::<u8>()? == 1);
            }
            APP_OPEN_URLS_IN_NEW_TABS => for u in d.decode::<Vec<Url>>()? { open(&u, true, false); },

            // Obraz bez karty graficznej: kompozytor oddaje klatki w bitmapach. Każdą trzeba zwrócić, inaczej strona stanie.
            VIEW_INSTALL_BACKING_STORES => {
                let (v, page, ids): (u64, u64, Vec<i32>) = (d.decode()?, d.decode()?, d.decode()?);
                let Some(&front) = ids.first() else { return Ok(()) };
                let l = d.decode::<Vec<Image>>().ok().and_then(|l| Stores::frames(ids, l));
                if !self.stores.entry(v).or_default().install(l) { post!(self, RELEASE_BACKING_STORE, page, front); }
            }
            VIEW_ADD_BACKING_STORES => { let (v, ids, l): (u64, Vec<i32>, Vec<Image>) = (d.decode()?, d.decode()?, d.decode()?); self.stores.entry(v).or_default().add(Stores::frames(ids, l)); }
            VIEW_RETIRE_BACKING_STORES => { let (v, ids): (u64, Vec<i32>) = (d.decode()?, d.decode()?); self.stores.entry(v).or_default().retire(&ids); }
            VIEW_PRESENT_BACKING_STORE => {
                let (v, page, i, size): (u64, u64, i32, Size) = (d.decode()?, d.decode()?, d.decode()?, d.decode()?);
                let free = self.stores.entry(v).or_default().present(i, size);
                post!(self, RELEASE_BACKING_STORE, page, free);
            }
            VIEW_ACCEPT_PRESENTED_BACKING_STORE => { let (v, _, r): (u64, i32, Rect) = (d.decode()?, d.decode()?, d.decode()?); self.draw(v, r); }
            VIEW_KEEP_FRONT_BACKING_STORE_AS_BACKUP => self.stores.entry(d.decode()?).or_default().keep(),
            VIEW_CLEAR_BACKUP_BACKING_STORE => self.stores.entry(d.decode()?).or_default().backup = None,
            VIEW_CLEAR_BACKING_STORES => self.stores.entry(d.decode()?).or_default().clear(),
            // Obraz z kartą graficzną: kompozytor daje własne okno (rodzaj 2), które wkładamy do naszego.
            PAGE_HOST_SET_REMOTE_LAYER => {
                let (_, kind, h): (u64, u8, u64) = (d.decode()?, d.decode()?, d.decode()?);
                emit(json!({"e": "layer", "v": 0, "ok": kind == 2}));
                if kind == 2 { window::SCREEN.clear(); window::adopt(h); }
            }
            VIEW_CURSOR_CHANGE => { let (v, k): (u64, u8) = (d.decode()?, d.decode()?); if v == self.shown { window::cursor(if k == 0 { d.decode()? } else { 0 }); } }

            // Klawisz, którego strona nie obsłużyła. Cofanie przyciskami myszy i powiększanie kółkiem robi sam Hub.
            VIEW_FINISH_HANDLING_KEY_EVENT => { let (v, _, k): (u64, u64, KeyEvent) = (d.decode()?, d.decode()?, d.decode()?); self.unhandled_key(v, &k); }

            // Schowek
            APP_SET_CLIPBOARD_TEXT => { let (t, k): (Utf8String, u8) = (d.decode()?, d.decode()?); if k == 0 { window::set_clipboard(&text(&t)); } }
            APP_INSERT_CLIPBOARD_ITEM => for _ in 0..d.decode_size()? {
                let (name, kind): (Utf8String, u8) = (d.decode()?, d.decode()?);
                // Dalej może stać plik, którego i tak nie wkładamy do schowka.
                if kind != 0 { break; }
                let t: ByteString = d.decode()?;
                if text(&name) == "text/plain" { window::set_clipboard(&bytes(&t)); }
            },
            APP_READ_CLIPBOARD_TEXT => reply!(self, to, Utf16String::from(window::clipboard().as_str())),
            APP_READ_CLIPBOARD_ITEM => reply!(self, to, 1u32, *"text/plain", 0u8, window::clipboard()),

            // Pobieranie
            APP_ASK_USER_FOR_DOWNLOAD_PATH => { let f: ByteString = d.decode()?; reply!(self, to, Some(download_path(&bytes(&f)))); }
            DOWNLOAD_ADDED | DOWNLOAD_UPDATED => {
                let x: Download = d.decode()?;
                emit(json!({"e": "download", "v": 0, "id": x.id, "path": bytes(&x.path), "got": x.got, "all": x.all.unwrap_or(0), "st": match x.status { 2 => 1, 3 | 4 => 2, _ => 0 }}));
            }
            _ => return self.question(to, d),
        }
        Ok(())
    }
    fn unhandled_key(&self, v: u64, k: &KeyEvent) {
        if k.kind != 0 || k.modifiers & !window::KEYPAD != window::CTRL { return; }
        match k.key {
            b'C' => post!(self, VIEW_COPY_SELECTION, v),
            b'X' => post!(self, VIEW_CUT_SELECTION, v),
            b'V' => post!(self, VIEW_PASTE, v, 0u8),
            b'A' => post!(self, VIEW_SELECT_ALL, v),
            b'Z' => post!(self, VIEW_UNDO, v),
            b'Y' => post!(self, VIEW_REDO, v),
            window::EQUAL | window::PLUS => post!(self, VIEW_ZOOM_IN, v),
            window::MINUS => post!(self, VIEW_ZOOM_OUT, v),
            b'0' => post!(self, VIEW_RESET_ZOOM, v),
            _ => {}
        }
    }
    /// Pytania strony. Każde musi dostać odpowiedź, inaczej strona stanie.
    fn question(&mut self, to: To, d: &mut Decoder<'_>) -> Res<()> {
        use client::*;
        // Komunikat zawsze mówi, od kogo jest, żeby strona nie mogła udawać Majestic albo innej strony.
        let said = |d: &mut Decoder<'_>| -> Res<String> {
            let (_, o, t): (u64, Origin, Utf16String) = (d.decode()?, d.decode()?, d.decode()?);
            Ok(format!("{}\n\n{}", if o.0 == "null" { "Komunikat strony:".into() } else { format!("Komunikat strony {}:", o.0) }, t.to_string_lossy()))
        };
        match to.id {
            VIEW_REQUEST_ALERT => dialogs::alert(said(d)?, move |e| reply!(e, to)),
            VIEW_REQUEST_CONFIRM => dialogs::confirm(said(d)?, dialogs::Kind::Ok, move |e, ok| reply!(e, to, ok)),
            VIEW_REQUEST_PROMPT => {
                let (t, x) = (said(d)?, d.decode::<Utf16String>()?);
                dialogs::ask(t, vec![("Odpowiedź:", x.to_string_lossy(), false)], move |e, r| reply!(e, to, r.as_ref().map(|r| Utf16String::from(r[0].as_str()))));
            }
            VIEW_REQUEST_BEFORE_UNLOAD => dialogs::confirm("Opuścić stronę? Niezapisane zmiany przepadną.".into(), dialogs::Kind::Ok, move |e, ok| reply!(e, to, ok)),
            VIEW_REQUEST_PASTE_CONFIRMATION => dialogs::confirm("Strona chce odczytać schowek. Pozwolić?".into(), dialogs::Kind::Yes, move |e, ok| reply!(e, to, ok)),
            VIEW_REQUEST_EXTERNAL_URL_CONFIRMATION => reply!(self, to, false),
            VIEW_REQUEST_SECURITY_KEY_PROMPT => reply!(self, to),
            VIEW_REQUEST_PERMISSION => {
                let (_, name, o): (u64, u8, Origin) = (d.decode()?, d.decode()?, d.decode()?);
                let what = match name { 0 => "kamera", 1 => "lokalizacja", 2 => "mikrofon", 3 => "powiadomienia", _ => "dodatkowa funkcja przeglądarki" };
                // 1: pozwól raz, 3: odrzuć bez zapamiętania.
                dialogs::confirm(format!("Strona {} prosi o uprawnienie: {what}.\n\nPozwolić tym razem?", o.0), dialogs::Kind::No, move |e, ok| reply!(e, to, if ok { 1u8 } else { 3 }));
            }
            VIEW_REQUEST_PASSKEY_CHOICE => reply!(self, to, None::<u32>),
            VIEW_REQUEST_PIN => reply!(self, to, None::<String>),
            VIEW_REQUEST_AUTHENTICATION => {
                let (_, u): (u64, Url) = (d.decode()?, d.decode()?);
                let site = url::Url::parse(&u.0).map(|u| u.origin().ascii_serialization()).unwrap_or(u.0);
                dialogs::ask(format!("Strona {site} prosi o login i hasło."), vec![("Login:", String::new(), false), ("Hasło:", String::new(), true)], move |e, r| {
                    reply!(e, to, r.as_ref().map(|r| Utf16String::from(r[0].as_str())), Utf16String::from(r.as_ref().map_or("", |r| r[1].as_str())));
                });
            }
            VIEW_REQUEST_DATE_PICKER => reply!(self, to, None::<Utf16String>),
            VIEW_REQUEST_COLOR_PICKER => { let (v, p): (u64, u64) = (d.decode()?, d.decode()?); post!(self, VIEW_COLOR_PICKER_UPDATE, v, p, None::<u32>, 1i32); }
            // Udostępnianie ekranu: Majestic nie ma wyboru okna, więc strona dostaje odmowę.
            VIEW_REQUEST_DISPLAY_CAPTURE_CHOICE => reply!(self, to, None::<u8>),
            EXTERNAL_URL_RESOLVE_HANDLER => reply!(self, to, None::<u64>, *"", false),
            APP_DISPLAY_ERROR_DIALOG => {
                let t = text(&d.decode()?);
                let Some((v, u)) = plain_page(&t) else { emit(json!({"e": "note", "v": 0, "text": t})); return Ok(()) };
                let host = u.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("").to_string();
                dialogs::confirm(format!("Nie udało się otworzyć strony {host} szyfrowanym połączeniem.\n\nBez szyfrowania inni w sieci mogą podejrzeć albo podmienić to, co przesyłasz. Nie wpisuj tam haseł.\n\nOtworzyć mimo to?"), dialogs::Kind::No, move |_, ok| if ok { emit(json!({"e": "http", "v": v, "url": u})); });
            }
            VIEW_REQUEST_FILE_PICKER => {
                dialogs::pick_file(move |e, f| {
                    let file = f.and_then(|p| Some((p.file_name()?.to_string_lossy().into_owned(), std::fs::File::open(&p).ok()?)));
                    e.reply(to, |m| {
                        m.encode_size(file.is_some() as usize)?;
                        // Nazwa, plik jako uchwyt (wariant 0) i brak daty zmiany.
                        if let Some((n, f)) = file { m.encode(&Utf16String::from(n.as_str()))?; m.encode(&0u8)?; m.encode_owned(File(unsafe { OwnedDescriptor::from_raw(f.into_raw_handle() as usize, DescriptorKind::Handle) }))?; m.encode(&None::<i64>)?; }
                        Ok(())
                    });
                });
            }
            VIEW_REQUEST_SELECT_DROPDOWN => {
                let (_, at, _, l): (u64, Rect, f32, Vec<Select>) = (d.decode()?, d.decode()?, d.decode()?, d.decode()?);
                // Podpowiedzi do pola tekstowego zabierałyby klawiaturę w trakcie pisania.
                if matches!(l.first(), None | Some(Select::Hint)) { reply!(self, to, None::<u32>); return Ok(()); }
                dialogs::select(at, l, move |e, i| reply!(e, to, i));
            }
            VIEW_REQUEST_CONTEXT_MENU => { let (v, m): (u64, Menu) = (d.decode()?, d.decode()?); dialogs::page_menu(m, move |e, c, m| e.chosen(v, c, m)); }
            _ => self.abandon(to),
        }
        Ok(())
    }
    fn chosen(&self, v: u64, c: dialogs::Choice, m: Menu) {
        use dialogs::Choice::*;
        let (link, image) = (m.link.as_deref().and_then(parse), m.image.as_deref().and_then(parse));
        match c {
            Back => post!(self, VIEW_TRAVERSE_THE_HISTORY_BY_DELTA, v, -1i32),
            Forward => post!(self, VIEW_TRAVERSE_THE_HISTORY_BY_DELTA, v, 1i32),
            Reload => post!(self, VIEW_RELOAD, v, false),
            OpenLink => if let Some(u) = link { post!(self, VIEW_OPEN_URL_IN_NEW_TAB, v, u, 1i32); },
            CopyLink => window::set_clipboard(&without_trackers(m.link.as_deref().unwrap_or(""))),
            OpenImage => if let Some(u) = image { post!(self, VIEW_OPEN_URL_IN_NEW_TAB, v, u, 0i32); },
            // Cel: 1 to obraz. Działanie: 4 to pobranie bez pytania o miejsce.
            SaveImage => post!(self, VIEW_DO_CONTEXT_MENU_NAVIGATION_ACTION, v, m.id, 1u8, 4u8),
            Undo => post!(self, VIEW_UNDO, v),
            Cut => post!(self, VIEW_CUT_SELECTION, v),
            Copy => post!(self, VIEW_COPY_SELECTION, v),
            Paste => post!(self, VIEW_PASTE, v, 0u8),
            All => post!(self, VIEW_SELECT_ALL, v),
        }
    }
}
/// Adres bez parametrów, które służą tylko do śledzenia. Resztę zostawia co do znaku.
fn without_trackers(u: &str) -> String {
    const NAMES: [&str; 19] = ["fbclid", "gclid", "gclsrc", "dclid", "wbraid", "gbraid", "msclkid", "yclid", "ysclid", "twclid", "ttclid", "igshid", "igsh", "mc_cid", "mc_eid", "mkt_tok", "_hsenc", "_hsmi", "srsltid"];
    let (page, part) = u.split_at(u.find('#').unwrap_or(u.len()));
    let Some((base, query)) = page.split_once('?').filter(|_| u.starts_with("http")) else { return u.into() };
    let kept: Vec<&str> = query.split('&').filter(|p| { let n = p.split('=').next().unwrap_or(""); !n.starts_with("utm_") && !NAMES.contains(&n) }).collect();
    format!("{base}{}{}{part}", if kept.is_empty() { "" } else { "?" }, kept.join("&"))
}
fn parse(s: &str) -> Option<Url> { url::Url::parse(s).ok().map(|u| Url(u.into())) }

/// Hub::UIInfo w kolejności pól, zapisane szesnastkowo, bo idzie w wierszu poleceń.
fn ui_info() -> Result<String, EncodeError> {
    let mut e = Encoder::new();
    let none = None::<u8>;
    e.encode(&Vec::<String>::new())?; // skróty przeglądarki
    e.encode(&none)?; e.encode(&none)?; // czcionki
    e.encode(&1i32)?; // ciemny interfejs
    for _ in 0..6 { e.encode(&false)?; } // obraz w obrazie, lokalizacja, tłumacz i pisownia
    for _ in 0..3 { e.encode(&none)?; } // zgody systemu na mikrofon, kamerę i lokalizację
    // Kolejno: schowek zaznaczenia, pasek menu, karty pionowe, okna prywatne, własne ramki, rozpęd przewijania, elastyczność,
    // skok paska, paski zawsze widoczne, mniej ruchu, więcej kontrastu.
    for on in [false, false, false, true, false, true, false, false, false, false, false] { e.encode(&on)?; }
    e.encode(&["pl-PL", "pl", "en-US", "en"].map(String::from).to_vec())?;
    e.encode(&none)?; e.encode(&none)?; // karta graficzna okna i węzeł DRM
    e.encode(&Vec::<u64>::new())?;
    Ok(e.finish().0.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
#[test]
fn copied_links_lose_trackers() {
    for (i, o) in [("https://a.pl/x?utm_source=n&id=5&fbclid=z#utm_a", "https://a.pl/x?id=5#utm_a"), ("https://a.pl/?gclid=1", "https://a.pl/"), ("https://a.pl/?a=%20&b&c=", "https://a.pl/?a=%20&b&c="),
        ("https://a.pl/#?utm_source=1", "https://a.pl/#?utm_source=1"), ("mailto:a@b.pl?utm_source=1", "mailto:a@b.pl?utm_source=1"), ("", "")] { assert_eq!(without_trackers(i), o); }
}
/// Prośba o zgodę na stronę bez HTTPS: „majestic-http <karta> <adres>”. Dodaje ją do Huba ladybird.patch.
fn plain_page(t: &str) -> Option<(u64, String)> {
    let (v, u) = t.strip_prefix("majestic-http ")?.split_once(' ')?;
    Some((v.parse().ok()?, u.starts_with("http://").then(|| u.to_string())?))
}
/// Wolna nazwa w folderze Pobrane.
fn download_path(name: &str) -> String {
    let dir = std::env::var("USERPROFILE").unwrap_or_default() + "\\Downloads\\";
    let name: String = name.rsplit(['/', '\\']).next().unwrap_or("").chars().map(|c| if c < ' ' || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let name = if name.is_empty() { "pobrane" } else { &name };
    let (stem, ext) = name.rfind('.').map_or((name, ""), |i| name.split_at(i));
    (0..1000).map(|n| if n == 0 { format!("{dir}{name}") } else { format!("{dir}{stem} ({n}){ext}") }).find(|p| !Path::new(p).exists()).unwrap_or_else(|| format!("{dir}{name}"))
}
#[cfg(test)]
#[test]
fn asks_only_about_plain_pages() {
    assert_eq!(plain_page("majestic-http 7 http://a.pl/x y"), Some((7, "http://a.pl/x y".into())));
    assert!(plain_page("majestic-http 7 https://a.pl/").is_none() && plain_page("majestic-http x http://a.pl/").is_none() && plain_page("Inny błąd").is_none());
}
