//! De onde vem a imagem (monitor, janela ou área) e o laço que captura, codifica e envia.
use crate::proto::ShareInfo;
use crate::room::Room;
use crate::share::{Mode, Plan, Quality, encoders};
use crate::sender::{self, Attempt, Notice, Out};
use crate::video::{Codec, Packet};
use anyhow::Result;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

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

/// Todos os jeitos de transmitir isto, do melhor ao mais compatível.
pub fn attempts(src: &Source, area: Area, plan: &Plan) -> Vec<Attempt> {
    let mut plans = vec![*plan];
    if plan.codec == Codec::Hevc {
        // Placa sem HEVC: volta ao H.264, que qualquer uma tem.
        let mut p = Plan { codec: Codec::H264, ..*plan };
        // O H.264 das placas para em 4096 no lado maior.
        let long = p.width.max(p.height);
        if long > 4096 {
            (p.width, p.height) = (p.width * 4096 / long & !1, p.height * 4096 / long & !1);
        }
        plans.push(p);
    }
    let one = |p: Plan| {
        // Fora do Windows só há o x264, que não faz HEVC.
        encoders(p.codec).iter().filter(move |(name, _)| p.codec == Codec::H264 || *name != "libx264").map(move |(name, opts)| Attempt {
            filter: filter(src, area, &p, name),
            encoder: name.to_string(),
            opts: opts.to_string(),
            codec: p.codec,
            bitrate: p.bitrate,
            fps: p.fps,
            pace: src.target == Target::Test,
        })
    };
    plans.into_iter().flat_map(one).collect()
}

impl Out for Room {
    fn viewers(&self) -> usize {
        self.viewers()
    }
    fn needs_key(&self) -> bool {
        self.needs_key()
    }
    fn relayed(&self) -> bool {
        self.relayed()
    }
    fn congestion(&self) -> Option<u64> {
        self.congestion()
    }
    fn send(&self, p: Packet) {
        self.send_video(p);
    }
    fn set_share(&self, i: Option<ShareInfo>) {
        self.set_share(i);
    }
}

/// Experimenta todos os codificadores com o monitor principal, sem precisar de ninguém na sala.
/// Devolve o relatório e se ao menos um funciona.
pub fn check(program: &Path) -> (String, bool) {
    let Some(src) = sources().into_iter().next() else { return ("Nenhum monitor encontrado.".into(), false) };
    let base = plan(&src, Area::Full, &Quality { fps: 60, ..Default::default() });
    let mut tries = attempts(&src, Area::Full, &Plan { codec: Codec::Hevc, ..base });
    tries.sort_by_key(|t| t.codec == Codec::Hevc);
    let r = sender::check(program, &tries, std::time::Duration::from_secs(2));
    let mut s = format!("Teste de transmissão: {}×{} a {} FPS\n", base.width, base.height, base.fps);
    for (l, _) in &r {
        tracing::info!("teste de transmissão: {l}");
        s += &format!("- {l}\n");
    }
    (s, r.iter().any(|(_, ok)| *ok))
}

pub struct Sharing {
    stop: Arc<AtomicBool>,
    pub info: ShareInfo,
    pub encoder: String,
}

impl Sharing {
    /// Começa a transmitir na sala, num processo à parte ([`crate::sender`]). `program`: o executável do app.
    /// Bloqueia por alguns instantes: não chame da thread da tela.
    pub fn start(program: &Path, room: Room, src: Source, area: Area, q: Quality, notice: impl Fn(Notice) + Send + 'static) -> Result<Self> {
        let plan = plan(&src, area, &q);
        let stop = Arc::new(AtomicBool::new(false));
        let r = sender::start(program.to_owned(), attempts(&src, area, &plan), Arc::new(room), q.mode != Mode::Manual, stop.clone(), notice)?;
        Ok(Self { stop, info: r.info, encoder: r.encoder })
    }
    /// Já acabou sozinha; o aviso saiu ou está saindo.
    pub fn over(&self) -> bool {
        self.stop.load(Relaxed)
    }
}
impl Drop for Sharing {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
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
    fn hevc_cai_para_h264() {
        let p = Plan { codec: Codec::Hevc, width: 5120, ..plan(&SRC, Area::Full, &Quality::default()) };
        let v = attempts(&SRC, Area::Full, &p);
        assert_eq!(v.len(), if cfg!(windows) { 7 } else { 1 });
        let last = v.last().unwrap();
        assert_eq!((last.encoder.as_str(), last.codec), ("libx264", Codec::H264));
        assert!(last.filter.contains("width=4096:height=1152"), "{}", last.filter);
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
