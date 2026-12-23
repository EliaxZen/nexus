//! Opus: codificador e decodificador. O decodificador entra no colchão adaptativo (NetEq) e usa a
//! rede neural do próprio Opus para inventar o pedacinho de voz que a internet perdeu.
use super::RATE;
use neteq::api::{AudioDecoder, AudioDecoderFactory, DecodeResult, EncodedAudioFrame, ParseResult, SdpAudioFormat, SpeechType};
use opusic_sys as ffi;
use std::ffi::c_int;
use std::ptr::{NonNull, null};

/// Maior pacote que o Opus produz.
const MAX_PACKET: usize = 1275;
/// 10 ms por canal: o passo de tudo por aqui.
const STEP: usize = 480;

pub struct Encoder {
    st: NonNull<ffi::OpusEncoder>,
    ch: usize,
}
// O estado do Opus não guarda nada da thread onde nasceu; só não pode ser usado por duas ao mesmo tempo.
unsafe impl Send for Encoder {}

impl Encoder {
    /// `music`: preserva instrumentos e o som do PC em vez de priorizar a fala. Na fala, cada pacote
    /// leva uma cópia simples do anterior: com 10% de perda, a nota de qualidade vai de 2,7 a 4,0.
    pub fn new(ch: usize, bits: i32, music: bool) -> Self {
        let app = if music { ffi::OPUS_APPLICATION_AUDIO } else { ffi::OPUS_APPLICATION_VOIP };
        let mut e = 0;
        let st = unsafe { ffi::opus_encoder_create(RATE as i32, ch as c_int, app, &mut e) };
        let mut s = Self { st: NonNull::new(st).expect("opus"), ch };
        s.set(ffi::OPUS_SET_BITRATE_REQUEST, bits);
        // Silêncio vira pacotes de 1 ou 2 bytes: a ligação continua viva quase de graça.
        s.set(ffi::OPUS_SET_DTX_REQUEST, !music as c_int);
        s.set(ffi::OPUS_SET_INBAND_FEC_REQUEST, !music as c_int);
        s.set(ffi::OPUS_SET_PACKET_LOSS_PERC_REQUEST, if music { 0 } else { 5 });
        s
    }
    fn set(&mut self, what: c_int, value: c_int) {
        unsafe { ffi::opus_encoder_ctl(self.st.as_ptr(), what, value) };
    }
    pub fn encode(&mut self, pcm: &[f32]) -> Option<Vec<u8>> {
        let mut out = vec![0u8; MAX_PACKET];
        let n = unsafe { ffi::opus_encode_float(self.st.as_ptr(), pcm.as_ptr(), (pcm.len() / self.ch) as c_int, out.as_mut_ptr(), MAX_PACKET as i32) };
        out.truncate(usize::try_from(n).ok()?);
        Some(out)
    }
}
impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { ffi::opus_encoder_destroy(self.st.as_ptr()) }
    }
}

/// Canais do pacote (1 ou 2), lidos do primeiro byte.
pub fn channels(packet: &[u8]) -> usize {
    if packet.first().is_some_and(|b| b & 4 != 0) { 2 } else { 1 }
}

/// Duração em amostras por canal; 0 se o pacote não presta.
pub fn samples(packet: &[u8]) -> u32 {
    if packet.is_empty() {
        return 0;
    }
    unsafe { ffi::opus_packet_get_nb_samples(packet.as_ptr(), packet.len() as i32, RATE as i32) }.max(0) as u32
}

pub struct Decoder {
    st: NonNull<ffi::OpusDecoder>,
    ch: usize,
}
unsafe impl Send for Decoder {}

impl Decoder {
    pub fn new(ch: usize) -> Self {
        let mut e = 0;
        let st = NonNull::new(unsafe { ffi::opus_decoder_create(RATE as i32, ch as c_int, &mut e) }).expect("opus");
        // 5 liga a rede que esconde perdas. Acima disso ele também "embeleza" a voz, mas nas medições
        // custou cinco vezes mais processador para a mesma nota.
        unsafe { ffi::opus_decoder_ctl(st.as_ptr(), ffi::OPUS_SET_COMPLEXITY_REQUEST, 5 as c_int) };
        Self { st, ch }
    }
    /// Pacote vazio = inventar o que faltou. Devolve amostras por canal.
    pub fn run(&mut self, packet: &[u8], out: &mut [i16], fec: bool) -> Option<usize> {
        let p = if packet.is_empty() { null() } else { packet.as_ptr() };
        let n = unsafe { ffi::opus_decode(self.st.as_ptr(), p, packet.len() as i32, out.as_mut_ptr(), (out.len() / self.ch) as c_int, fec as c_int) };
        usize::try_from(n).ok()
    }
}
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { ffi::opus_decoder_destroy(self.st.as_ptr()) }
    }
}

/// Um quadro esperando a vez no colchão.
struct Frame {
    data: Vec<u8>,
    /// É a cópia simples do quadro anterior que veio dentro deste pacote.
    fec: bool,
    samples: usize,
}
impl EncodedAudioFrame for Frame {
    fn duration(&self) -> usize {
        self.samples
    }
    fn is_dtx_packet(&self) -> bool {
        self.data.len() <= 2
    }
    fn decode(&self, d: &mut dyn AudioDecoder, out: &mut [i16]) -> Option<DecodeResult> {
        let mut kind = SpeechType::Speech;
        let run = if self.fec { AudioDecoder::decode_redundant } else { AudioDecoder::decode };
        let n = run(d, &self.data, RATE as i32, out, &mut kind);
        Some(DecodeResult { num_decoded_samples: usize::try_from(n).ok()?, speech_type: kind })
    }
}

impl AudioDecoder for Decoder {
    fn parse_payload(&mut self, data: Vec<u8>, ts: u32) -> Vec<ParseResult> {
        let mut v = vec![];
        if !data.is_empty() && unsafe { ffi::opus_packet_has_lbrr(data.as_ptr(), data.len() as i32) } == 1 {
            let one = unsafe { ffi::opus_packet_get_samples_per_frame(data.as_ptr(), RATE as i32) } as u32;
            v.push(ParseResult::new(ts.wrapping_sub(one), 1, Box::new(Frame { data: data.clone(), fec: true, samples: one as usize })));
        }
        let n = samples(&data) as usize;
        v.push(ParseResult::new(ts, 0, Box::new(Frame { data, fec: false, samples: n })));
        v
    }
    fn decode_internal(&mut self, d: &[u8], _: i32, out: &mut [i16], kind: &mut SpeechType) -> i32 {
        *kind = if d.len() <= 2 { SpeechType::ComfortNoise } else { SpeechType::Speech };
        let room = if d.is_empty() { (STEP * self.ch).min(out.len()) } else { out.len() };
        self.run(d, &mut out[..room], false).map_or(-1, |n| (n * self.ch) as i32)
    }
    fn decode_redundant_internal(&mut self, d: &[u8], _: i32, out: &mut [i16], kind: &mut SpeechType) -> i32 {
        *kind = SpeechType::Speech;
        let one = unsafe { ffi::opus_packet_get_samples_per_frame(d.as_ptr(), RATE as i32) } as usize * self.ch;
        let room = one.min(out.len());
        self.run(d, &mut out[..room], true).map_or(-1, |n| (n * self.ch) as i32)
    }
    fn generate_plc(&mut self, want: usize, out: &mut Vec<i16>) {
        // Pedido absurdo: deixa o NetEq se virar com o método clássico.
        while want <= 10 * STEP && out.len() < want * self.ch {
            let at = out.len();
            out.resize(at + STEP * self.ch, 0);
            if self.run(&[], &mut out[at..], false) != Some(STEP) {
                return out.clear();
            }
        }
    }
    fn reset(&mut self) {
        unsafe { ffi::opus_decoder_ctl(self.st.as_ptr(), ffi::OPUS_RESET_STATE) };
    }
    fn packet_duration(&self, d: &[u8]) -> i32 {
        if d.is_empty() { STEP as i32 } else { samples(d) as i32 }
    }
    fn sample_rate_hz(&self) -> i32 {
        RATE as i32
    }
    fn channels(&self) -> usize {
        self.ch
    }
}

pub struct Factory;
impl AudioDecoderFactory for Factory {
    fn make_decoder(&self, f: &SdpAudioFormat) -> Option<Box<dyn AudioDecoder>> {
        (f.name == "opus").then(|| Box::new(Decoder::new(f.num_channels)) as Box<dyn AudioDecoder>)
    }
}
