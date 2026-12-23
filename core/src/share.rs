//! Opções de compartilhamento: resolução, FPS, modo e taxa de bits.
use crate::video::Codec;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Resolution {
    #[default]
    Native,
    P2160,
    P1440,
    P1080,
    P720,
}
impl Resolution {
    pub const ALL: [Self; 5] = [Self::Native, Self::P2160, Self::P1440, Self::P1080, Self::P720];
    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "Nativa",
            Self::P2160 => "4K",
            Self::P1440 => "1440p",
            Self::P1080 => "1080p",
            Self::P720 => "720p",
        }
    }
    /// Nunca aumenta a imagem: só reduz, mantendo a proporção, com lados pares.
    pub fn fit(self, (w, h): (u32, u32)) -> (u32, u32) {
        let max = match self {
            Self::Native => u32::MAX,
            Self::P2160 => 2160,
            Self::P1440 => 1440,
            Self::P1080 => 1080,
            Self::P720 => 720,
        };
        let short = w.min(h);
        let s = if short > max { max as f64 / short as f64 } else { 1.0 };
        let even = |v: u32| (((v as f64 * s).round() as u32) & !1).max(2);
        (even(w), even(h))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Mode {
    #[default]
    Auto,
    /// Texto e código: mais bits por quadro.
    Sharp,
    /// Jogos e vídeo: todos os quadros que o monitor der.
    Smooth,
    Manual,
}
impl Mode {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Sharp, Self::Smooth, Self::Manual];
}

pub const FPS: [u32; 6] = [0, 30, 60, 120, 144, 240];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Quality {
    pub resolution: Resolution,
    /// 0 = o máximo do monitor.
    pub fps: u32,
    pub mode: Mode,
    /// Só vale no modo manual.
    pub mbps: u32,
    pub audio: bool,
    /// Ao transmitir uma janela, manda só o som dela.
    pub own_audio: bool,
    /// Som da tela em 256 kbps em vez de 160.
    pub rich_audio: bool,
}
impl Default for Quality {
    fn default() -> Self {
        Self { resolution: Resolution::Native, fps: 0, mode: Mode::Auto, mbps: 40, audio: true, own_audio: true, rich_audio: false }
    }
}

/// O que será de fato transmitido.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u64,
    pub codec: Codec,
}

impl Quality {
    pub fn audio_kbps(&self) -> u32 {
        if self.rich_audio { 256 } else { 160 }
    }
    pub fn plan(&self, source: (u32, u32), hz: u32) -> Plan {
        let (width, height) = self.resolution.fit(source);
        let hz = hz.max(30);
        let fps = match (self.fps, self.mode) {
            (0, Mode::Sharp) => hz.min(60),
            (0, _) => hz,
            (f, _) => f.min(hz),
        };
        // O H.264 por hardware para em 4096 de largura e sofre acima de 4K60; o HEVC não.
        let load = width as u64 * height as u64 * fps as u64;
        let codec = if width > 4096 || height > 4096 || load > 2560 * 1440 * 120 { Codec::Hevc } else { Codec::H264 };
        let bpp = match (codec, self.mode) {
            (Codec::H264, Mode::Sharp) => 0.10,
            (Codec::H264, _) => 0.075,
            (Codec::Hevc, Mode::Sharp) => 0.075,
            (Codec::Hevc, _) => 0.055,
        };
        let bitrate = match self.mode {
            Mode::Manual => self.mbps.clamp(1, 300) as u64 * 1_000_000,
            _ => ((load as f64 * bpp) as u64).clamp(2_000_000, 120_000_000),
        };
        Plan { width, height, fps, bitrate, codec }
    }
}

/// Codificadores a tentar, do mais rápido ao mais compatível.
pub fn encoders(codec: Codec) -> &'static [(&'static str, &'static str)] {
    const X264: (&str, &str) = ("libx264", "preset=ultrafast:tune=zerolatency:forced-idr=1");
    if cfg!(windows) {
        match codec {
            Codec::H264 => &[
                ("h264_nvenc", "preset=p3:tune=ull:rc=cbr:delay=0:zerolatency=1:forced-idr=1"),
                ("h264_amf", "usage=ultralowlatency:quality=speed:rc=cbr:forced_idr=1"),
                ("h264_mf", "hw_encoding=1:rate_control=cbr:scenario=display_remoting"),
                X264,
            ],
            Codec::Hevc => &[
                ("hevc_nvenc", "preset=p3:tune=ull:rc=cbr:delay=0:zerolatency=1:forced-idr=1"),
                ("hevc_amf", "usage=ultralowlatency:quality=speed:rc=cbr:forced_idr=1"),
                ("hevc_mf", "hw_encoding=1:rate_control=cbr:scenario=display_remoting"),
            ],
        }
    } else {
        &[X264]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const UHD: (u32, u32) = (3840, 2160);

    #[test]
    fn padrao_libera_4k_no_maximo_do_monitor() {
        let p = Quality::default().plan(UHD, 144);
        assert_eq!((p.width, p.height, p.fps, p.codec), (3840, 2160, 144, Codec::Hevc));
        assert!(p.bitrate >= 50_000_000);
    }
    #[test]
    fn nunca_passa_do_monitor() {
        let q = Quality { resolution: Resolution::P2160, fps: 240, ..Default::default() };
        let p = q.plan((1920, 1080), 60);
        assert_eq!((p.width, p.height, p.fps), (1920, 1080, 60));
    }
    #[test]
    fn reduz_mantendo_proporcao_e_lados_pares() {
        assert_eq!(Resolution::P1080.fit((3440, 1440)), (2580, 1080));
        assert_eq!(Resolution::P720.fit((1080, 2400)), (720, 1600));
        assert_eq!(Resolution::Native.fit((1367, 769)), (1366, 768));
    }
    #[test]
    fn manual_respeita_a_taxa_escolhida() {
        let q = Quality { mode: Mode::Manual, mbps: 150, ..Default::default() };
        assert_eq!(q.plan(UHD, 60).bitrate, 150_000_000);
    }
    #[test]
    fn nitidez_segura_o_fps_automatico_mas_nao_o_escolhido() {
        let q = Quality { mode: Mode::Sharp, ..Default::default() };
        assert_eq!(q.plan(UHD, 144).fps, 60);
        assert_eq!(Quality { fps: 144, ..q }.plan(UHD, 144).fps, 144);
    }
}
