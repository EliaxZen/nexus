//! De onde vem a imagem (monitor, janela ou área) e o laço que captura, codifica e envia.
use crate::proto::ShareInfo;
use crate::room::Room;
use crate::share::{Mode, Plan, Quality, encoders};
use crate::video::{Encoder, Next};
use anyhow::{Result, anyhow, bail};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Monitor(u64),
    Window(u64),
    /// Imagem de teste, usada fora do Windows.
    Test,
}

#[derive(Clone, Debug)]
pub struct Source {
    pub target: Target,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub hz: u32,
    /// Programa dono da janela, para transmitir só o som dele.
    pub process: Option<u32>,
}

/// Parte do monitor a transmitir.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Area {
    #[default]
    Full,
    Left,
    Right,
    /// Recorte 16:9 no centro, útil em ultrawide.
    Center,
}
impl Area {
    pub const ALL: [Self; 4] = [Self::Full, Self::Left, Self::Right, Self::Center];
    /// (esquerda, direita) em pixels a cortar.
    fn crop(self, (w, h): (u32, u32)) -> (u32, u32) {
        match self {
            Self::Full => (0, 0),
            Self::Left => (0, w / 2),
            Self::Right => (w / 2, 0),
            Self::Center => {
                let c = w.saturating_sub(h * 16 / 9) / 2;
                (c, c)
            }
        }
    }
}

fn filter(src: &Source, area: Area, plan: &Plan, encoder: &str) -> String {
    let Plan { width: w, height: h, fps, .. } = *plan;
    let grab = match src.target {
        Target::Test => return format!("testsrc2=size={w}x{h}:rate={fps},format=yuv420p"),
        Target::Monitor(m) => format!("hmonitor={m}"),
        Target::Window(m) => format!("hwnd={m}"),
    };
    let (l, r) = area.crop((src.width, src.height));
    // A placa de vídeo captura, corta e redimensiona; NVIDIA e AMD codificam sem a imagem sair dela.
    let tail = match encoder {
        "libx264" => ",hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p",
        e if e.ends_with("_mf") => ",scale_d3d11=format=nv12",
        _ => "",
    };
    format!("gfxcapture={grab}:max_framerate={fps}:crop_left={l}:crop_right={r}:width={w}:height={h}:resize_mode=scale_aspect:scale_mode=bicubic{tail}")
}

pub fn plan(src: &Source, area: Area, q: &Quality) -> Plan {
    let (l, r) = area.crop((src.width, src.height));
    q.plan((src.width - l - r, src.height), src.hz)
}

fn open(src: &Source, area: Area, plan: &Plan) -> Result<(Encoder, &'static str)> {
    let mut last = anyhow!("nenhum codificador disponível");
    for (name, opts) in encoders(plan.codec) {
        let _s = crate::diag::risky(&format!("transmitir: abrindo {name} em {}x{} a {} FPS", plan.width, plan.height, plan.fps));
        match Encoder::open(&filter(src, area, plan, name), name, opts, plan.bitrate, plan.fps) {
            Ok(e) => return Ok((e, name)),
            Err(e) => {
                tracing::info!("{name} indisponível: {e:#}");
                last = e;
            }
        }
    }
    Err(last)
}

pub struct Sharing {
    stop: Arc<AtomicBool>,
    pub info: ShareInfo,
    pub encoder: &'static str,
}

impl Sharing {
    /// Começa a transmitir na sala. `ended` é chamado uma vez se a captura acabar sozinha
    /// (janela fechada, por exemplo). Bloqueia por alguns instantes: não chame da thread da tela.
    pub fn start(room: Room, src: Source, area: Area, q: Quality, ended: impl FnOnce() + Send + 'static) -> Result<Self> {
        let mut plan = plan(&src, area, &q);
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        // Tudo numa thread só: a captura do Windows fica presa a quem a abriu.
        std::thread::Builder::new().name("nexus-share".into()).spawn(move || {
            let mut opened = open(&src, area, &plan);
            if opened.is_err() && plan.codec == crate::video::Codec::Hevc {
                // Placa sem HEVC: volta ao H.264, que qualquer uma tem.
                plan.codec = crate::video::Codec::H264;
                if plan.width > 4096 || plan.height > 4096 {
                    (plan.width, plan.height) = crate::share::Resolution::P1440.fit((plan.width, plan.height));
                }
                opened = open(&src, area, &plan);
            }
            let (enc, name) = match opened {
                Ok(x) => x,
                Err(e) => return drop(tx.send(Err(e))),
            };
            let info = ShareInfo { width: enc.width, height: enc.height, fps: plan.fps, codec: plan.codec };
            room.set_share(Some(info));
            tx.send(Ok((info, name))).ok();
            pump(&room, enc, &plan, q.mode != Mode::Manual, matches!(src.target, Target::Test), &stop2);
            if !stop2.swap(true, Relaxed) {
                room.set_share(None);
                ended();
            }
        })?;
        match rx.recv() {
            Ok(Ok((info, encoder))) => Ok(Self { stop, info, encoder }),
            Ok(Err(e)) => Err(e),
            Err(_) => bail!("a captura parou de repente"),
        }
    }
}
impl Drop for Sharing {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

fn pump(room: &Room, mut enc: Encoder, plan: &Plan, adapt: bool, pace: bool, stop: &AtomicBool) {
    let start = Instant::now();
    let mut n = 0u64;
    let mut asked = false;
    let mut rate = Rate::new(plan.bitrate);
    let mut last = Instant::now();
    let mut relayed = false;
    // O primeiro quadro é onde um driver ruim costuma cair.
    let (mut first, mut started) = (None, false);
    while !stop.load(Relaxed) {
        if room.viewers() == 0 {
            // Ninguém assistindo: não gasta placa de vídeo.
            std::thread::sleep(Duration::from_millis(30));
            continue;
        }
        if !started && first.is_none() {
            first = Some(crate::diag::risky("transmitir: primeiro quadro"));
        }
        if adapt && !relayed && room.relayed() {
            relayed = true;
            enc.set_bitrate(rate.start_low());
        }
        let want = room.needs_key();
        match enc.next(want && !asked) {
            Next::Packet(p) => {
                started = true;
                drop(first.take());
                asked = want && !p.key;
                room.send_video(p);
            }
            Next::Pending => asked |= want,
            Next::Idle => std::thread::sleep(Duration::from_millis(1)),
            Next::End => return,
        }
        if adapt && last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            if let Some(b) = rate.tick(room.congestion()) {
                tracing::info!("taxa de bits agora: {:.1} Mbps", b as f64 / 1e6);
                enc.set_bitrate(b);
            }
        }
        if pace {
            n += 1;
            let due = Duration::from_micros(n * 1_000_000 / plan.fps as u64);
            std::thread::sleep(due.saturating_sub(start.elapsed()));
        }
    }
}

/// Ajuste automático: desce direto para o que a rede entrega e sobe devagar até o alvo.
pub struct Rate {
    target: u64,
    now: u64,
    /// Onde engasgou da última vez.
    ceiling: u64,
    calm: u32,
}
impl Rate {
    pub fn new(target: u64) -> Self {
        Self { target, now: target, ceiling: u64::MAX, calm: 0 }
    }
    /// O retransmissor público entrega perto de 1 Mbps: começar alto só criaria fila.
    pub fn start_low(&mut self) -> u64 {
        self.now = self.target.min(800_000);
        self.now
    }
    /// Uma vez por segundo, com o resultado de `Room::congestion`.
    pub fn tick(&mut self, congestion: Option<u64>) -> Option<u64> {
        let old = self.now;
        if let Some(arrived) = congestion {
            self.calm = 0;
            self.ceiling = old;
            // Nunca corta mais que 3/4 de uma vez: num segundo ruim pode não ter chegado nada.
            self.now = (arrived * 8 / 10).clamp(old / 4, old * 7 / 10).max(300_000.min(self.target));
        } else {
            self.calm += 1;
            // Perto de onde engasgou, espera meio minuto antes de tentar passar.
            let near = old * 11 / 10 >= self.ceiling / 10 * 9;
            if self.calm >= if near { 30 } else { 5 } {
                if near {
                    self.ceiling = u64::MAX;
                }
                self.now = (old * 11 / 10).min(self.target);
            }
        }
        (self.now != old).then_some(self.now)
    }
}

#[cfg(not(windows))]
pub fn sources() -> Vec<Source> {
    if cfg!(target_os = "android") {
        return vec![];
    }
    vec![Source { target: Target::Test, title: "Imagem de teste".into(), width: 1920, height: 1080, hz: 60, process: None }]
}

#[cfg(windows)]
pub use win::sources;

#[cfg(windows)]
mod win {
    use super::{Source, Target};
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{BOOL, PCWSTR};

    fn wide(s: &[u16]) -> String {
        String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
    }
    fn mode(device: &[u16; 32]) -> DEVMODEW {
        let mut m = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        unsafe { _ = EnumDisplaySettingsW(PCWSTR(device.as_ptr()), ENUM_CURRENT_SETTINGS, &mut m) };
        m
    }
    fn info(m: HMONITOR) -> MONITORINFOEXW {
        let mut i = MONITORINFOEXW::default();
        i.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        unsafe { _ = GetMonitorInfoW(m, &mut i.monitorInfo) };
        i
    }

    unsafe extern "system" fn monitor(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        let out = unsafe { &mut *(out.0 as *mut Vec<Source>) };
        let i = info(m);
        let d = mode(&i.szDevice);
        let main = i.monitorInfo.dwFlags & 1 != 0;
        out.push(Source {
            target: Target::Monitor(m.0 as u64),
            title: format!("Monitor {}{}", out.len() + 1, if main { " (principal)" } else { "" }),
            width: d.dmPelsWidth,
            height: d.dmPelsHeight,
            hz: d.dmDisplayFrequency,
            process: None,
        });
        true.into()
    }

    unsafe extern "system" fn window(w: HWND, out: LPARAM) -> BOOL {
        let out = unsafe { &mut *(out.0 as *mut Vec<Source>) };
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(w, Some(&mut pid));
            let style = GetWindowLongW(w, GWL_EXSTYLE) as u32;
            if !IsWindowVisible(w).as_bool() || IsIconic(w).as_bool() || pid == GetCurrentProcessId() || style & WS_EX_TOOLWINDOW.0 != 0 {
                return true.into();
            }
            // Janelas de apps suspensos aparecem como visíveis, mas estão "encobertas".
            let mut cloaked = 0u32;
            _ = DwmGetWindowAttribute(w, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
            let mut t = [0u16; 256];
            let mut r = RECT::default();
            _ = DwmGetWindowAttribute(w, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), size_of::<RECT>() as u32);
            let (width, height) = ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32);
            if cloaked != 0 || GetWindowTextW(w, &mut t) == 0 || width < 100 || height < 100 {
                return true.into();
            }
            let hz = mode(&info(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST)).szDevice).dmDisplayFrequency;
            // Apps da loja ficam dentro de uma moldura do Windows; o som é de outro processo, que não dá para saber.
            let mut class = [0u16; 64];
            GetClassNameW(w, &mut class);
            let process = (wide(&class) != "ApplicationFrameWindow").then_some(pid);
            out.push(Source { target: Target::Window(w.0 as u64), title: wide(&t), width, height, hz, process });
        }
        true.into()
    }

    pub fn sources() -> Vec<Source> {
        let mut v: Vec<Source> = vec![];
        unsafe {
            _ = EnumDisplayMonitors(None, None, Some(monitor), LPARAM(&raw mut v as isize));
            _ = EnumWindows(Some(window), LPARAM(&raw mut v as isize));
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SRC: Source = Source { target: Target::Monitor(77), title: String::new(), width: 3440, height: 1440, hz: 120, process: None };

    #[test]
    fn centro_do_ultrawide_vira_16_9() {
        let p = plan(&SRC, Area::Center, &Quality::default());
        assert_eq!((p.width, p.height, p.fps), (2560, 1440, 120));
        let f = filter(&SRC, Area::Center, &p, "hevc_nvenc");
        assert!(f.contains("hmonitor=77:max_framerate=120:crop_left=440:crop_right=440:width=2560:height=1440"), "{f}");
        assert!(!f.contains("hwdownload"));
    }
    #[test]
    fn taxa_desce_com_perda_e_volta_ao_alvo() {
        let mut r = Rate::new(40_000_000);
        assert_eq!(r.tick(Some(39_000_000)), Some(28_000_000));
        assert_eq!(r.tick(Some(10_000_000)), Some(8_000_000));
        for _ in 0..90 {
            r.tick(None);
        }
        assert_eq!(r.now, 40_000_000);
        for _ in 0..40 {
            r.tick(Some(0));
        }
        assert_eq!(r.now, 300_000);
    }
}
