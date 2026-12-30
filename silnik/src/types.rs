//! Typy protokołu Huba w kolejności pól z plików .ipc. Z długich typów czytamy tylko początek, bo reszta jest zbędna.
use libcore_rust::anonymous_buffer::{AnonymousBuffer, SharedMemoryMapping};
use libipc_rust::{Decode, DecodeError, Decoder, Encode, EncodeError, Encoder, wire::{ByteString, File, Utf8String, Utf16String}};
use std::path::Path;

pub type Res<T> = Result<T, DecodeError>;
pub fn text(s: &Utf8String) -> String { String::from_utf8_lossy(s.as_bytes()).into_owned() }
pub fn bytes(s: &ByteString) -> String { String::from_utf8_lossy(&s.0).into_owned() }

/// Kilka wartości po kolei, tak jak pola struktury.
pub struct P<T>(pub T);
macro_rules! tuples { ($(($($t:ident)+))+) => { $(impl<$($t: Decode),+> Decode for P<($($t,)+)> {
    const MIN_ENCODED_SIZE: usize = 1;
    fn decode(d: &mut Decoder<'_>) -> Res<Self> { Ok(Self(($(d.decode::<$t>()?,)+))) }
})+ } }
tuples! { (A B) (A B C) (A B C D) (A B C D E) (A B C D E F) (A B C D E F G) }
impl<T: Decode, const N: usize> Decode for P<[T; N]> {
    const MIN_ENCODED_SIZE: usize = 1;
    fn decode(d: &mut Decoder<'_>) -> Res<Self> { let v = (0..N).map(|_| d.decode()).collect::<Res<Vec<T>>>()?; Ok(Self(v.try_into().unwrap_or_else(|_| unreachable!()))) }
}

#[derive(Encode, Decode, Clone, Copy, Default, PartialEq, Debug)]
pub struct Point { pub x: i32, pub y: i32 }
#[derive(Encode, Decode, Clone, Copy, Default, PartialEq, Debug)]
pub struct Size { pub w: i32, pub h: i32 }
#[derive(Encode, Decode, Clone, Copy, Default, PartialEq, Debug)]
pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }
impl Rect {
    pub fn clip(self, s: Size) -> Rect {
        let (x, y) = (self.x.max(0), self.y.max(0));
        Rect { x, y, w: self.x.saturating_add(self.w).min(s.w) - x, h: self.y.saturating_add(self.h).min(s.h) - y }
    }
}

/// Adres. Źródła adresów blob: pomijamy przy odbiorze i nie wysyłamy.
#[derive(Clone, Debug)]
pub struct Url(pub String);
impl Encode for Url {
    fn encode(&self, e: &mut Encoder) -> Result<(), EncodeError> { e.encode(self.0.as_str())?; e.encode(&false) }
}
impl Decode for Url {
    const MIN_ENCODED_SIZE: usize = 5;
    fn decode(d: &mut Decoder<'_>) -> Res<Self> {
        let s = bytes(&d.decode()?);
        if d.decode::<bool>()? {
            if d.decode::<bool>()? { d.decode::<Utf8String>()?; }
            d.decode::<Origin>()?;
        }
        Ok(Self(s))
    }
}

#[derive(Clone, Debug)]
pub struct Host(pub String);
impl Decode for Host {
    const MIN_ENCODED_SIZE: usize = 5;
    fn decode(d: &mut Decoder<'_>) -> Res<Self> {
        Ok(Self(match d.decode::<u8>()? {
            0 => std::net::Ipv4Addr::from(d.decode::<u32>()?).to_string(),
            1 => { let b: [u8; 16] = d.decode::<Vec<u8>>()?.try_into().map_err(|_| DecodeError::InvalidValue("IPv6"))?; format!("[{}]", std::net::Ipv6Addr::from(b)) }
            2 | 3 => text(&d.decode()?),
            _ => return Err(DecodeError::InvalidValue("host")),
        }))
    }
}
/// Pochodzenie strony jako tekst, np. „https://a.pl”.
#[derive(Clone, Debug)]
pub struct Origin(pub String);
fn origin_tuple(d: &mut Decoder<'_>) -> Res<String> {
    let (scheme, host, port) = (d.decode::<Option<Utf8String>>()?, d.decode::<Host>()?, d.decode::<Option<u16>>()?);
    d.decode::<Option<Host>>()?;
    Ok(format!("{}://{}{}", scheme.map(|s| text(&s)).unwrap_or_default(), host.0, port.map(|p| format!(":{p}")).unwrap_or_default()))
}
impl Decode for Origin {
    const MIN_ENCODED_SIZE: usize = 1;
    fn decode(d: &mut Decoder<'_>) -> Res<Self> {
        if !d.decode::<bool>()? { return origin_tuple(d).map(Self); }
        d.decode::<Vec<u8>>()?;
        d.decode::<u8>()?;
        if d.decode::<bool>()? { origin_tuple(d)?; }
        Ok(Self("null".into()))
    }
}

/// Bitmapa we wspólnej pamięci.
pub struct Bitmap { pub size: Size, pub format: u32, map: SharedMemoryMapping }
impl Bitmap {
    /// Kopiuje fragment wiersza, licząc w pikselach.
    pub fn row(&self, x: usize, y: usize, to: &mut [u8]) -> bool { self.map.copy_to((y * self.size.w as usize + x) * 4, to).is_ok() }
    pub fn rgba(&self) -> Option<Vec<u8>> {
        let mut px = vec![0; self.size.w as usize * self.size.h as usize * 4];
        self.map.copy_to(0, &mut px).ok()?;
        // 1 i 2 to BGRx i BGRA, 3 i 4 to RGBx i RGBA.
        for p in px.as_chunks_mut::<4>().0 {
            if self.format <= 2 { p.swap(0, 2); }
            if self.format % 2 == 1 { p[3] = 255; }
        }
        Some(px)
    }
}
/// Bitmapa z wiadomości; brak, gdy nadawca nie miał obrazu.
pub struct Shared(pub Option<Bitmap>);
impl Decode for Shared {
    const MIN_ENCODED_SIZE: usize = 1;
    fn decode(d: &mut Decoder<'_>) -> Res<Self> {
        if !d.decode::<bool>()? { return Ok(Self(None)); }
        let (File(h), size, format, _alpha) = (d.decode()?, d.decode::<Size>()?, d.decode::<u32>()?, d.decode::<u32>()?);
        let n = (size.w as i64).checked_mul(size.h as i64).and_then(|n| n.checked_mul(4)).filter(|n| size.w > 0 && size.h > 0 && *n <= i32::MAX as i64);
        let n = n.filter(|_| (1..=4).contains(&format) && !h.is_socket()).ok_or(DecodeError::InvalidValue("bitmap"))?;
        let buffer = AnonymousBuffer { shared_memory: Some((n as u64, std::fs::File::from(h).into())) };
        let map = buffer.map_read_only().map_err(|_| DecodeError::InvalidValue("bitmap memory"))?;
        Ok(Self(Some(Bitmap { size, format, map })))
    }
}
/// Bufor klatki. Na Windows zawsze jest bitmapą.
pub struct Image(pub Option<Bitmap>);
impl Decode for Image {
    const MIN_ENCODED_SIZE: usize = 2;
    fn decode(d: &mut Decoder<'_>) -> Res<Self> {
        if d.decode::<u8>()? != 0 { return Err(DecodeError::InvalidValue("shared image")); }
        Ok(Self(d.decode::<Shared>()?.0))
    }
}

#[derive(Encode, Decode, Clone, Debug)]
pub struct KeyEvent {
    /// 0 to wciśnięcie, 1 zwolnienie.
    pub kind: u8,
    pub key: u8, pub modifiers: u32, pub code_point: u32, pub repeat: bool, pub insert_text: bool,
    pub scrolled: bool, pub nothing_to_scroll: Option<u64>, pub id: u64, pub commands: Vec<Command>, pub native_binding: bool,
    pub physical_key: u8, pub unmodified_key: u8,
}
/// Polecenia edycji wysyła tylko macOS, więc lista jest zawsze pusta.
#[derive(Encode, Decode, Clone, Debug)]
pub struct Command { pub kind: u8 }

pub const MOUSE_DOWN: u8 = 0;
pub const MOUSE_UP: u8 = 1;
pub const MOUSE_MOVE: u8 = 2;
pub const MOUSE_LEAVE: u8 = 3;
pub const MOUSE_WHEEL: u8 = 5;
#[derive(Encode, Decode, Clone, Debug, Default)]
pub struct MouseEvent {
    pub kind: u8, pub position: Point, pub screen: Point, pub button: u8, pub buttons: u8, pub modifiers: u32,
    pub dx: f64, pub dy: f64, pub ticks_x: f64, pub ticks_y: f64, pub precision: u8, pub phase: u8, pub clicks: i32,
    pub scrolled: bool, pub id: u64, pub scrollbar: Option<Scrollbar>, pub pointer: Option<Pointer>, pub gesture: Option<Gesture>,
    pub locked: Option<Moved>, pub ends_middle_scroll: bool,
}
#[derive(Encode, Decode, Clone, Debug)]
pub struct Moved { pub x: f32, pub y: f32 }
#[derive(Encode, Decode, Clone, Debug)]
pub struct Scrollbar { pub context: u64, pub node: i64, pub kind: u8, pub pseudo: u8 }
#[derive(Encode, Decode, Clone, Debug)]
pub struct Pointer { pub id: i32, pub kind: u8, pub w: f64, pub h: f64, pub pressure: f64, pub tangential: f64, pub tilt_x: i32, pub tilt_y: i32, pub twist: i32, pub altitude: f64, pub azimuth: f64 }
#[derive(Encode, Decode, Clone, Debug)]
pub struct Gesture { pub id: u64, pub lasts: bool, pub step: u64, pub left_to_ui: bool }

/// Stan karty (Hub::ViewState).
#[derive(Decode)]
pub struct ViewState {
    _url: Url, pub url: Url, pub title: Utf16String, _handle: Utf8String, pub loading: bool,
    _crash: P<(bool, Utf8String, bool)>, _report: P<(Option<ByteString>, Option<Utf8String>)>,
    pub zoom: f64, _host: Utf8String, _pid: i32, _flags: P<[bool; 4]>, pub back: bool, pub fwd: bool, _more: P<[bool; 3]>,
    _targets: Vec<Target>, _target: Option<Utf8String>, _quality: bool, pub blocking: Blocking, _input: Input, _mute: i32, pub audio: bool, _uses: P<[bool; 3]>, _color: u32, _site: Option<Origin>, _rows: Vec<P<(u8, Option<u8>, bool, bool)>>,
}
#[derive(Decode)]
struct Target { _language: Utf8String, _flags: P<[bool; 4]>, _download: Vec<Utf8String> }
#[derive(Decode)]
struct Input { _flags: P<[bool; 2]>, _cursor: Point, _text: P<(Utf16String, Utf16String)>, _caret: Option<Rect>, _mode: u8 }
#[derive(Decode)]
pub struct Blocking { _site: Option<Utf8String>, _state: u8, pub resources: Vec<P<(Utf8String, Utf8String)>> }

#[derive(Decode)]
pub struct Download { pub id: u64, _private: u8, _url: Url, pub path: ByteString, pub status: u8, pub got: u64, pub all: Option<u64> }

#[derive(Decode)]
pub struct Process {
    _child: u64, pub pid: i32, _kind: u8, _private: u8, _title: Option<Utf16String>, _site: Option<Url>, _owner: Option<u64>, _cpu: f32, _memory: u64,
    _page: Option<Page>, _tabs: Vec<Tab>, _frames: Vec<P<(Url, bool)>>,
}
#[derive(Decode)]
struct Page { _view: u64, _url: Url, _kind: u8 }
#[derive(Decode)]
struct Tab { _title: Utf16String, _page: Page, _pressure: u32, _inactive: Option<u32>, _seconds: Option<i64> }

#[derive(Decode)]
pub struct Item { pub id: u32, pub label: Utf16String, _value: Utf16String, pub selected: bool, pub disabled: bool }
pub enum Select { One(Item), Group(Utf16String, Vec<Item>), Line, Hint }
impl Decode for Select {
    const MIN_ENCODED_SIZE: usize = 1;
    fn decode(d: &mut Decoder<'_>) -> Res<Self> {
        Ok(match d.decode::<u8>()? {
            0 => Self::One(d.decode()?),
            1 => Self::Group(d.decode()?, d.decode()?),
            2 => Self::Line,
            3 => { d.decode::<P<(u32, Utf16String, Utf16String, bool)>>()?; Self::Hint }
            _ => return Err(DecodeError::InvalidValue("select item")),
        })
    }
}

/// To, czego potrzebuje menu pod prawym przyciskiem.
pub struct Menu { pub at: Point, pub editable: bool, pub selected: bool, pub link: Option<String>, pub image: Option<String> }
impl Decode for Menu {
    const MIN_ENCODED_SIZE: usize = 1;
    fn decode(d: &mut Decoder<'_>) -> Res<Self> {
        let (kind, at, editable) = (d.decode::<u8>()?, d.decode()?, d.decode()?);
        let selected = d.decode::<Option<Utf8String>>()?.is_some();
        d.decode::<Option<Lookup>>()?;
        d.decode::<P<(Point, Option<Utf16String>, Vec<Utf16String>, bool, bool)>>()?;
        let link = d.decode::<bool>()?.then(|| d.decode::<Url>()).transpose()?.map(|u| u.0);
        // Obraz stoi za całym opisem linku. Gdy opisu nie da się przejść, menu ma sam link.
        let past = link.is_none() || navigation_rest(d).is_ok();
        let image = (kind == 2 && past).then(|| d.decode::<Option<Url>>().ok().flatten()).flatten().map(|u| u.0);
        Ok(Self { at, editable, selected, link, image })
    }
}
#[derive(Decode)]
struct Lookup { _text: Utf8String, _style: Option<P<(Utf8String, f32, Option<f32>, u16, u8)>>, _at: Option<Point> }
#[derive(Decode)]
struct Policies { _csp: Vec<Csp>, _embedder: P<(u8, Utf16String, u8, Utf16String)>, _referrer: i32, _top: bool, _insecure: u8, _upgrade: Vec<P<(Host, Option<u16>)>> }
#[derive(Decode)]
struct Csp { _directives: Vec<P<(Utf16String, Vec<Utf16String>)>>, _disposition: u8, _source: i32, _origin: Origin, _text: Utf8String }
#[derive(Decode)]
struct Settings {
    _id: Utf8String, _url: Url, _top: P<(Option<Url>, Option<Origin>)>, _base: Url, _origin: Origin, _flags: P<[bool; 2]>, _policies: Policies,
    _isolated: P<(u8, u8, Option<u64>, u8)>, _time: f64,
}
/// Opis nawigacji (Web::HTML::PreparedNavigationDescriptor), z którego potrzebujemy samego adresu.
pub fn navigation(d: &mut Decoder<'_>) -> Res<(Url, bool)> { let u = d.decode()?; Ok((u, navigation_rest(d).is_ok())) }
/// Opis nawigacji po adresie: pomijamy go, żeby dojść do następnego pola.
fn navigation_rest(d: &mut Decoder<'_>) -> Res<()> {
    match d.decode::<u8>()? {
        0 => {}
        1 => { d.decode::<Utf16String>()?; }
        _ => { d.decode::<P<(Option<Vec<u8>>, i32, Vec<P<(Utf16String, Utf16String)>>)>>()?; }
    }
    d.decode::<P<(u8, Option<Vec<u8>>, i32, i32, Utf16String, u8, i32)>>()?;
    d.decode::<P<(bool, u32, bool)>>()?;
    if d.decode::<bool>()? {
        d.decode::<Settings>()?;
        if d.decode::<u8>()? == 0 { d.decode::<Url>()?; }
        d.decode::<P<(Origin, bool, Policies, bool)>>()?;
    }
    d.decode::<P<(Policies, bool, bool)>>()?;
    d.decode::<P<(Origin, Url, Option<u64>)>>()?;
    Ok(())
}

const ROLES: &str = "Accent Base BaseText Black Blue Button ButtonText ColorSchemeBackground ColorSchemeForeground Cyan Green Gutter InactiveSelection LightSelection DarkSelection Link Magenta PlaceholderText Red Selection SyntaxComment SyntaxControlKeyword SyntaxIdentifier SyntaxKeyword SyntaxNumber SyntaxOperator SyntaxPreprocessorStatement SyntaxPunctuation SyntaxString SyntaxType ThreedShadow1 Tooltip TooltipText White Window Yellow";
fn color(s: &str) -> Option<u32> {
    if let Some(h) = s.strip_prefix('#') {
        let n = u32::from_str_radix(h, 16).ok()?;
        return match h.len() {
            3 => Some(0xff00_0000 | (((n >> 8) & 15) * 0x11_0000) | (((n >> 4) & 15) * 0x1100) | ((n & 15) * 0x11)),
            6 => Some(0xff00_0000 | n),
            8 => Some(n.rotate_right(8)),
            _ => None,
        };
    }
    Some(0xff00_0000 | match s {
        "white" => 0xffffff, "black" => 0, "blue" => 0xff, "olivedrab" => 0x6b8e23, "greenyellow" => 0xadff2f, "orange" => 0xffa500, "violet" => 0xee82ee,
        "deepskyblue" => 0xbfff, "orchid" => 0xda70d6, "lightskyblue" => 0x87cefa, "darkgray" => 0xa9a9a9,
        _ => return None,
    })
}
/// Motyw Ladybirda z pliku .ini jako tablica kolorów i znacznik ciemnego wyglądu (Gfx::SystemTheme).
pub fn theme(p: &Path) -> std::io::Result<AnonymousBuffer> {
    let ini = std::fs::read_to_string(p)?;
    let get = |k: &str| ini.lines().filter_map(|l| l.split_once('=')).find(|(n, _)| n.trim() == k).map(|(_, v)| v.trim());
    let mut b = vec![0u8; 4];
    for r in ROLES.split(' ') { b.extend(get(r).and_then(color).unwrap_or(0xff00_0000).to_ne_bytes()); }
    b.extend([0, (get("IsDark") == Some("true")) as u8, 0, 0]);
    let buffer = AnonymousBuffer::create(b.len())?;
    buffer.map_read_write()?.copy_from(0, &b).map_err(|_| std::io::Error::other("motyw"))?;
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn round<T: Encode>(v: &T) -> Vec<u8> { let mut e = Encoder::new(); e.encode(v).unwrap(); e.finish().0 }
    #[test]
    fn urls_and_origins() {
        let b = round(&Url("https://a.pl/".into()));
        assert_eq!(b.len(), 4 + 13 + 1);
        assert_eq!(Decoder::new(&b, []).decode::<Url>().unwrap().0, "https://a.pl/");
        // Pochodzenie: jawne, https, nazwa, port 8080, bez domeny.
        let mut e = Encoder::new();
        e.encode(&false).unwrap(); e.encode(&true).unwrap(); e.encode("https").unwrap(); e.encode(&2u8).unwrap(); e.encode("a.pl").unwrap();
        e.encode(&true).unwrap(); e.encode(&8080u16).unwrap(); e.encode(&false).unwrap();
        let b = e.finish().0;
        let mut d = Decoder::new(&b, []);
        assert_eq!(d.decode::<Origin>().unwrap().0, "https://a.pl:8080");
        assert!(d.is_at_end());
    }
    #[test]
    fn events_have_the_size_ladybird_expects() {
        let k = KeyEvent { kind: 0, key: 65, modifiers: 2, code_point: 97, repeat: false, insert_text: true, scrolled: false, nothing_to_scroll: None, id: 0, commands: vec![], native_binding: false, physical_key: 65, unmodified_key: 65 };
        assert_eq!(round(&k).len(), 1 + 1 + 4 + 4 + 3 + 1 + 8 + 4 + 1 + 2);
        assert_eq!(round(&MouseEvent::default()).len(), 1 + 16 + 2 + 4 + 32 + 2 + 4 + 1 + 8 + 4 + 1);
    }
    #[test]
    fn colors_and_clipping() {
        assert_eq!((color("#88c"), color("#3daee980"), color("white"), color("nic")), (Some(0xff8888cc), Some(0x803daee9), Some(0xffffffff), None));
        assert_eq!(Rect { x: -5, y: 2, w: 20, h: 100 }.clip(Size { w: 10, h: 10 }), Rect { x: 0, y: 2, w: 10, h: 8 });
        assert_eq!(ROLES.split(' ').count(), 36);
    }
}
