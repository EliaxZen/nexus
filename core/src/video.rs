//! Codificador e decodificador de vídeo (FFmpeg por baixo, via `native/nxvideo.c`).
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

unsafe extern "C" {
    fn nx_enc_open(f: *const c_char, c: *const c_char, o: *const c_char, br: i64, fps: c_int, gop: c_int, err: *mut c_char, n: c_int) -> *mut c_void;
    fn nx_enc_next(e: *mut c_void, force: c_int, data: *mut *const u8, len: *mut c_int, key: *mut c_int, pts: *mut i64) -> c_int;
    fn nx_enc_size(e: *mut c_void, w: *mut c_int, h: *mut c_int);
    fn nx_enc_set_bitrate(e: *mut c_void, b: i64);
    fn nx_enc_close(e: *mut c_void);
    fn nx_probe(hevc: c_int, data: *const u8, len: c_int, w: *mut c_int, h: *mut c_int) -> c_int;
    fn nx_dec_open(codec: *const c_char, try_hw: c_int, threads: c_int, w: c_int, h: c_int, head: *const u8, head_len: c_int) -> *mut c_void;
    fn nx_dec_send(d: *mut c_void, data: *const u8, len: c_int) -> c_int;
    fn nx_dec_frame(d: *mut c_void, mw: c_int, mh: c_int, w: *mut c_int, h: *mut c_int) -> c_int;
    fn nx_dec_rgba(d: *mut c_void, dst: *mut u8, threads: c_int) -> c_int;
    fn nx_dec_close(d: *mut c_void);
    fn nx_log_level(l: c_int);
    #[cfg(target_os = "android")]
    fn nx_set_jvm(vm: *mut c_void);
}

/// O FFmpeg precisa da JavaVM para usar os decodificadores de hardware do Android.
#[cfg(target_os = "android")]
pub fn set_jvm(vm: *mut c_void) {
    unsafe { nx_set_jvm(vm) }
}

pub fn quiet_logs() {
    unsafe { nx_log_level(16) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    H264,
    Hevc,
}

#[derive(Clone, Debug)]
pub struct Packet {
    pub data: bytes::Bytes,
    pub key: bool,
    pub pts_us: u64,
}

/// Captura e codificação em um passo só: `filter` diz de onde vem a imagem.
pub struct Encoder {
    raw: *mut c_void,
    pub width: u32,
    pub height: u32,
}
// O ponteiro só é usado por uma thread de cada vez (`&mut self`).
unsafe impl Send for Encoder {}

pub enum Next {
    Packet(Packet),
    /// Sem novidade na tela.
    Idle,
    /// Quadro entregue ao codificador; o pacote sai na próxima chamada.
    Pending,
    /// Acabou ou falhou; o número é o do FFmpeg.
    End(i32),
}

impl Encoder {
    pub fn open(filter: &str, encoder: &str, opts: &str, bitrate: u64, fps: u32) -> Result<Self> {
        let (f, c, o) = (CString::new(filter)?, CString::new(encoder)?, CString::new(opts)?);
        let mut err = [0 as c_char; 256];
        // Quadros-chave só sob demanda ou a cada 10 s: eles são grandes e causam engasgos.
        let raw = unsafe { nx_enc_open(f.as_ptr(), c.as_ptr(), o.as_ptr(), bitrate as i64, fps as c_int, (fps * 10) as c_int, err.as_mut_ptr(), 256) };
        if raw.is_null() {
            bail!("{}", unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy());
        }
        let (mut w, mut h) = (0, 0);
        unsafe { nx_enc_size(raw, &mut w, &mut h) };
        Ok(Self { raw, width: w as u32, height: h as u32 })
    }

    pub fn next(&mut self, force_key: bool) -> Next {
        let (mut data, mut len, mut key, mut pts) = (std::ptr::null(), 0, 0, 0);
        match unsafe { nx_enc_next(self.raw, force_key as c_int, &mut data, &mut len, &mut key, &mut pts) } {
            1 => Next::Packet(Packet {
                data: bytes::Bytes::copy_from_slice(unsafe { std::slice::from_raw_parts(data, len as usize) }),
                key: key != 0,
                pts_us: pts as u64,
            }),
            0 => Next::Idle,
            2 => Next::Pending,
            e => Next::End(e),
        }
    }

    pub fn set_bitrate(&mut self, bitrate: u64) {
        unsafe { nx_enc_set_bitrate(self.raw, bitrate as i64) }
    }
}
impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { nx_enc_close(self.raw) }
    }
}

/// Imagem pronta para desenhar, RGBA de 8 bits sem espaço entre as linhas.
pub struct Picture<B> {
    pub width: u32,
    pub height: u32,
    pub pixels: B,
}

pub struct Decoder {
    raw: *mut c_void,
    threads: c_int,
    codec: Codec,
    size: (c_int, c_int),
}
unsafe impl Send for Decoder {}

/// O decodificador do celular falhou uma vez: daqui em diante usa o do processador.
static NO_MEDIACODEC: AtomicBool = AtomicBool::new(false);
const EAGAIN: c_int = -11;

fn probe(codec: Codec, data: &[u8]) -> Option<(c_int, c_int)> {
    let (mut w, mut h) = (0, 0);
    (unsafe { nx_probe((codec == Codec::Hevc) as c_int, data.as_ptr(), data.len() as c_int, &mut w, &mut h) } != 0).then_some((w, h))
}

impl Decoder {
    pub fn open(codec: Codec) -> Result<Self> {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8)) as c_int;
        let mut d = Self { raw: std::ptr::null_mut(), threads, codec, size: (0, 0) };
        if cfg!(not(target_os = "android")) {
            d.start(&[])?;
        }
        Ok(d)
    }

    fn start(&mut self, head: &[u8]) -> Result<()> {
        let (hw, sw) = match self.codec {
            Codec::H264 => (c"h264_mediacodec", c"h264"),
            Codec::Hevc => (c"hevc_mediacodec", c"hevc"),
        };
        unsafe { nx_dec_close(self.raw) };
        self.raw = std::ptr::null_mut();
        let (w, h) = self.size;
        if cfg!(target_os = "android") && !NO_MEDIACODEC.load(Relaxed) {
            self.raw = unsafe { nx_dec_open(hw.as_ptr(), 0, self.threads, w, h, head.as_ptr(), head.len() as c_int) };
            if self.raw.is_null() {
                NO_MEDIACODEC.store(true, Relaxed);
            }
        }
        if self.raw.is_null() {
            self.raw = unsafe { nx_dec_open(sw.as_ptr(), 1, self.threads, 0, 0, std::ptr::null(), 0) };
        }
        ensure!(!self.raw.is_null(), "este aparelho não decodifica {:?}", self.codec);
        Ok(())
    }

    /// Entrega um pacote e devolve só o quadro mais novo; os atrasados são pulados.
    pub fn decode<B>(&mut self, data: &[u8], max: (u32, u32), alloc: impl FnMut(u32, u32) -> B) -> Result<Option<Picture<B>>>
    where
        B: AsMut<[u8]>,
    {
        if cfg!(target_os = "android") {
            // Celular girou ou a resolução mudou: o decodificador precisa ser reaberto no tamanho novo.
            if let Some(size) = probe(self.codec, data).filter(|s| *s != self.size || self.raw.is_null()) {
                self.size = size;
                self.start(data)?;
            }
            if self.raw.is_null() {
                return Ok(None);
            }
        }
        let r = self.feed(data, max, alloc);
        if r.is_err() {
            NO_MEDIACODEC.store(true, Relaxed);
        }
        r
    }

    fn feed<B: AsMut<[u8]>>(&mut self, data: &[u8], max: (u32, u32), mut alloc: impl FnMut(u32, u32) -> B) -> Result<Option<Picture<B>>> {
        let mut sent = unsafe { nx_dec_send(self.raw, data.as_ptr(), data.len() as c_int) };
        let mut tries = 0;
        let mut out = None;
        loop {
            let (mut w, mut h) = (0, 0);
            match unsafe { nx_dec_frame(self.raw, max.0 as c_int, max.1 as c_int, &mut w, &mut h) } {
                1 => {
                    let mut pixels = alloc(w as u32, h as u32);
                    assert_eq!(pixels.as_mut().len(), (w * h * 4) as usize);
                    if unsafe { nx_dec_rgba(self.raw, pixels.as_mut().as_mut_ptr(), self.threads) } < 0 {
                        bail!("falha ao converter o quadro");
                    }
                    out = Some(Picture { width: w as u32, height: h as u32, pixels });
                }
                // Fila do aparelho cheia: espera abrir espaço e entrega de novo.
                0 if sent == EAGAIN && tries < 40 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(3));
                    sent = unsafe { nx_dec_send(self.raw, data.as_ptr(), data.len() as c_int) };
                }
                0 => break,
                e => bail!("falha ao decodificar ({e})"),
            }
        }
        if sent < 0 && out.is_none() {
            bail!("pacote de vídeo inválido ({sent})");
        }
        Ok(out)
    }
}
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { nx_dec_close(self.raw) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_o_tamanho_no_cabecalho() {
        assert_eq!(probe(Codec::H264, include_bytes!("../tests/data/quadro.h264")), Some((720, 1600)));
        assert_eq!(probe(Codec::H264, &[0, 0, 0, 1, 0x41, 0x9a]), None);
    }
}
