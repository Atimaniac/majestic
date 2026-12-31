//! Rysowanie ramki przez DirectX 12, tak jak strony. Kartę i programy rysujące przygotowuje osobny wątek,
//! bo trwa to dłużej niż cała reszta startu.
use slint::wgpu_30::{WGPUConfiguration, wgpu::{self, *}};
use std::{future::Future, pin::pin, sync::{Mutex, mpsc::{Receiver, channel}}, task::{Context, Poll, Waker}};

struct Gpu { instance: Instance, adapter: Adapter, device: Device, queue: Queue }
static READY: Mutex<Option<(Receiver<Gpu>, Receiver<()>)>> = Mutex::new(None);
/// Kod zakończenia po utracie karty (DXGI_ERROR_DEVICE_REMOVED). Po nim łącznik otwiera Majestic ponownie.
const LOST: u32 = 0x887A_0005;

/// Poza przeglądarką wgpu kończy te prace od razu.
fn now<T>(f: impl Future<Output = T>) -> Option<T> {
    match pin!(f).poll(&mut Context::from_waker(Waker::noop())) { Poll::Ready(v) => Some(v), Poll::Pending => None }
}

/// Zaczyna przygotowanie karty w tle. Najpierw oddaje kartę, a programy rysujące kończy, gdy okno już powstaje.
pub fn prepare() {
    let ((gpu, ready), (warmed, done)) = (channel(), channel());
    *READY.lock().unwrap() = Some((ready, done));
    std::thread::spawn(fonts);
    std::thread::spawn(move || if let Some(g) = open() {
        let (device, queue) = (g.device.clone(), g.queue.clone());
        let _ = gpu.send(g);
        warm(&device, &queue);
        let _ = warmed.send(());
    });
}
/// Czeka na programy rysujące. Bez tego pierwsza klatka skompilowałaby je drugi raz.
pub fn wait() { if let Some((_, done)) = READY.lock().unwrap().take() { let _ = done.recv(); } }

/// Wybiera sposób rysowania. Bez karty graficznej z DirectX 12 ramkę rysuje procesor.
pub fn select() -> Result<(), slint::PlatformError> {
    let s = slint::BackendSelector::new().backend_name("winit".into());
    let gpu = READY.lock().unwrap().as_ref().and_then(|(ready, _)| ready.recv().ok());
    match gpu {
        Some(Gpu { instance, adapter, device, queue }) => {
            // Bez tego Slint jeszcze dwa razy otwiera wszystkie karty, żeby sprawdzić to, co już wiadomo.
            unsafe { std::env::set_var("SLINT_WGPU_CPU", "1"); }
            s.renderer_name("femtovg-wgpu".into()).require_wgpu_30(WGPUConfiguration::Manual { instance, adapter, device, queue }).select()
        }
        None => s.renderer_name("software".into()).select(),
    }
}

fn open() -> Option<Gpu> {
    let mut o = BackendOptions::default();
    // Okno Majestic nie jest przezroczyste, więc wystarczy zwykły bufor okna.
    o.dx12.presentation_system = Dx12SwapchainKind::DxgiFromHwnd;
    // DEBUG nie włącza tu żadnej kontroli: tylko pomija optymalizację programów rysujących, która wydłuża start.
    let instance = Instance::new(InstanceDescriptor { backends: Backends::DX12, flags: InstanceFlags::DEBUG, backend_options: o, memory_budget_thresholds: Default::default(), display: None });
    let adapter = now(instance.request_adapter(&RequestAdapterOptions::default()))?.ok()?;
    if adapter.get_info().device_type == DeviceType::Cpu { return None; }
    // Tablica obrazów, które ramka trzyma naraz. Domyślny milion miejsc zajmuje kilkadziesiąt MB, a ramka używa kilkudziesięciu.
    let limits = Limits { max_non_sampler_bindings: 65_536, ..Limits::downlevel_defaults().using_resolution(adapter.limits()) };
    let (device, queue) = now(adapter.request_device(&DeviceDescriptor { label: None, required_features: Features::empty(), required_limits: limits, experimental_features: ExperimentalFeatures::disabled(), memory_hints: MemoryHints::MemoryUsage, trace: Trace::Off }))?.ok()?;
    // Po resecie sterownika tego okna nie da się już narysować, więc Majestic kończy się i wraca z kartami.
    device.set_device_lost_callback(|why, text| if why == DeviceLostReason::Unknown {
        eprintln!("Karta graficzna zniknęła: {text}");
        unsafe { let _ = windows::Win32::System::Threading::TerminateProcess(windows::Win32::System::Threading::GetCurrentProcess(), LOST); }
    });
    Some(Gpu { instance, adapter, device, queue })
}

/// Windows długo zbiera listę czcionek, a potem trzyma ją dla całego programu. Slint zapyta o nią, gdy karta będzie gotowa.
fn fonts() {
    use windows::Win32::Graphics::DirectWrite::*;
    let mut c = None;
    unsafe { if let Ok(f) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) { let _ = f.GetSystemFontCollection(&mut c, false); } }
}

/// Rysuje próbkę poza ekranem. Kompilacja programów rysujących trwa ponad pół sekundy, a urządzenie zapamiętuje jej wynik.
fn warm(device: &Device, queue: &Queue) {
    use femtovg::{Canvas, Color, Paint, Path, renderer::WGPURenderer};
    let Ok(mut c) = Canvas::new(WGPURenderer::new(device.clone(), queue.clone())) else { return };
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: None, size: Extent3d { width: 64, height: 64, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: TextureDimension::D2,
        format: TextureFormat::Bgra8Unorm, usage: TextureUsages::RENDER_ATTACHMENT, view_formats: &[],
    });
    c.set_size(64, 64, 1.0);
    c.clear_rect(0, 0, 64, 64, Color::black());
    let mut p = Path::new();
    p.rounded_rect(4.0, 4.0, 40.0, 40.0, 8.0);
    c.fill_path(&p, &Paint::color(Color::white()));
    c.stroke_path(&p, &Paint::color(Color::white()));
    queue.submit(c.flush_to_output(&t));
}
