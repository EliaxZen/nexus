//! Voz: microfone -> cancelamento de eco e ruído -> Opus -> rede, e o caminho de volta com mixagem.
use crate::room::Audio;
use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use iroh::EndpointId;
use sonora::config::{EchoCanceller, GainController2, NoiseSuppression};
use sonora::{AudioProcessing, Config, StreamConfig as ApmStream};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

const RATE: u32 = 48_000;
/// 10 ms, o bloco do processador de áudio.
const BLOCK: usize = 480;
/// Colchão antes de começar a tocar e limite antes de cortar o atraso (amostras estéreo).
const START: usize = 48 * 60 * 2;
const LIMIT: usize = 48 * 240 * 2;

struct Track {
    dec: opus::Decoder,
    next: Option<u32>,
    queue: VecDeque<f32>,
    playing: bool,
    level: f32,
}

/// Junta o áudio de todo mundo. A rede alimenta, a placa de som consome.
#[derive(Default)]
pub struct Mixer {
    tracks: Mutex<HashMap<(EndpointId, Audio), Track>>,
    pub deafened: AtomicBool,
}

impl Mixer {
    pub fn push(&self, id: EndpointId, kind: Audio, seq: u32, data: &[u8]) {
        let mut tracks = self.tracks.lock().unwrap();
        let t = tracks.entry((id, kind)).or_insert_with(|| Track {
            dec: opus::Decoder::new(RATE, opus::Channels::Stereo).unwrap(),
            next: None,
            queue: VecDeque::new(),
            playing: false,
            level: 0.0,
        });
        let mut buf = [0f32; 5760 * 2];
        // Diferença com sinal: aceita a volta do contador e identifica pacote atrasado.
        let gap = t.next.map_or(0, |n| seq.wrapping_sub(n) as i32);
        if (-50..0).contains(&gap) {
            return;
        }
        if (1..=5).contains(&gap) {
            for _ in 0..gap {
                if let Ok(n) = t.dec.decode_float(&[], &mut buf[..960 * 2], false) {
                    t.queue.extend(&buf[..n * 2]);
                }
            }
        }
        t.next = Some(seq.wrapping_add(1));
        let Ok(n) = t.dec.decode_float(data, &mut buf, false) else { return };
        t.level = level(&buf[..n * 2]);
        t.queue.extend(&buf[..n * 2]);
        if t.queue.len() > LIMIT {
            let cut = t.queue.len() - START;
            t.queue.drain(..cut);
        }
    }

    /// Soma um bloco estéreo a 48 kHz.
    pub fn pull(&self, out: &mut [f32]) {
        out.fill(0.0);
        let deaf = self.deafened.load(Relaxed);
        for t in self.tracks.lock().unwrap().values_mut() {
            t.playing |= t.queue.len() >= START;
            if !t.playing {
                continue;
            }
            for o in out.iter_mut() {
                let Some(s) = t.queue.pop_front() else {
                    t.playing = false;
                    t.level = 0.0;
                    break;
                };
                if !deaf {
                    *o += s;
                }
            }
        }
        for o in out {
            *o = o.clamp(-1.0, 1.0);
        }
    }

    pub fn remove(&self, id: EndpointId) {
        self.tracks.lock().unwrap().retain(|(i, _), _| *i != id);
    }
    pub fn speaking(&self, id: EndpointId) -> bool {
        self.tracks.lock().unwrap().get(&(id, Audio::Voice)).is_some_and(|t| t.playing && t.level > 0.01)
    }
}

fn level(s: &[f32]) -> f32 {
    (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt()
}

/// Reamostragem linear por canal. Suficiente para voz e sem atraso.
struct Resampler {
    step: f64,
    pos: f64,
    prev: [f32; 2],
}
impl Resampler {
    fn new(from: u32, to: u32) -> Self {
        Self { step: from as f64 / to as f64, pos: 0.0, prev: [0.0; 2] }
    }
    /// `input` com `ch` canais intercalados.
    fn run(&mut self, input: &[f32], ch: usize, mut out: impl FnMut(f32)) {
        for f in input.chunks_exact(ch) {
            while self.pos < 1.0 {
                for c in 0..ch {
                    out(self.prev[c] + (f[c] - self.prev[c]) * self.pos as f32);
                }
                self.pos += self.step;
            }
            self.pos -= 1.0;
            self.prev[..ch].copy_from_slice(f);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    /// Nome do aparelho; vazio = padrão do sistema.
    pub input: String,
    pub output: String,
    pub noise: bool,
}

type Send_ = Arc<dyn Fn(Audio, &[u8]) + Send + Sync>;

pub struct Voice {
    pub muted: Arc<AtomicBool>,
    mic: Arc<AtomicU32>,
    pub mixer: Arc<Mixer>,
    lost: Arc<AtomicBool>,
    _stop: mpsc::Sender<()>,
    /// Problema ao abrir o microfone ou a saída, para avisar na tela.
    pub problem: Option<String>,
}

pub fn devices() -> (Vec<String>, Vec<String>) {
    let host = cpal::default_host();
    let name = |d: cpal::Device| d.description().ok().map(|d| d.name().to_owned());
    (host.input_devices().map(|i| i.filter_map(name).collect()).unwrap_or_default(), host.output_devices().map(|i| i.filter_map(name).collect()).unwrap_or_default())
}

impl Voice {
    pub fn start(opt: Options, mixer: Arc<Mixer>, muted: Arc<AtomicBool>, send: Send_) -> Self {
        let mic = Arc::new(AtomicU32::new(0));
        let (stop, stopped) = mpsc::channel::<()>();
        let (ready, is_ready) = mpsc::channel();
        let lost = Arc::new(AtomicBool::new(false));
        let (m, mu, mx, gone) = (mic.clone(), muted.clone(), mixer.clone(), lost.clone());
        // Os streams do cpal ficam presos à thread que os criou.
        std::thread::Builder::new()
            .name("nexus-audio".into())
            .spawn(move || {
                let (mic_tx, mic_rx) = mpsc::sync_channel::<Vec<f32>>(64);
                let (ref_tx, ref_rx) = mpsc::sync_channel::<Vec<f32>>(64);
                let out = open_output(&opt.output, mx, ref_tx, gone.clone());
                let inp = open_input(&opt.input, mic_tx, gone);
                let problem = match (&inp, &out) {
                    (Err(e), _) => {
                        tracing::warn!("microfone: {e:#}");
                        Some("Não achei um microfone. Confira se está conectado e com permissão de uso.".into())
                    }
                    (_, Err(e)) => {
                        tracing::warn!("saída de som: {e:#}");
                        Some("Não achei onde tocar o som. Confira o fone ou a caixa.".into())
                    }
                    _ => None,
                };
                ready.send(problem).ok();
                let worker = std::thread::spawn(move || process(mic_rx, ref_rx, opt.noise, &mu, &m, &*send));
                stopped.recv().ok();
                drop((inp, out));
                worker.join().ok();
            })
            .unwrap();
        let problem = is_ready.recv_timeout(Duration::from_secs(5)).unwrap_or(Some("O som demorou para responder.".into()));
        Self { muted, mic, mixer, lost, _stop: stop, problem }
    }
    /// O fone saiu ou o sistema trocou de aparelho: é preciso começar de novo.
    pub fn lost(&self) -> bool {
        self.lost.load(Relaxed)
    }
    pub fn speaking(&self) -> bool {
        !self.muted.load(Relaxed) && f32::from_bits(self.mic.load(Relaxed)) > 0.01
    }
}

fn on_error(what: &'static str, lost: Arc<AtomicBool>) -> impl FnMut(cpal::Error) + Send + 'static {
    move |e| {
        tracing::warn!("{what}: {e}");
        if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated) {
            lost.store(true, Relaxed);
        }
    }
}

fn find(name: &str, all: Result<impl Iterator<Item = cpal::Device>, cpal::Error>, default: Option<cpal::Device>) -> Result<cpal::Device> {
    if !name.is_empty()
        && let Some(d) = all.ok().and_then(|mut i| i.find(|d| d.description().is_ok_and(|x| x.name() == name)))
    {
        return Ok(d);
    }
    default.ok_or_else(|| anyhow!("nenhum aparelho encontrado"))
}

fn open_input(name: &str, tx: mpsc::SyncSender<Vec<f32>>, lost: Arc<AtomicBool>) -> Result<cpal::Stream> {
    let host = cpal::default_host();
    let dev = find(name, host.input_devices(), host.default_input_device())?;
    let cfg = dev.default_input_config().context("sem acesso")?;
    let ch = cfg.channels() as usize;
    let mut rs = Resampler::new(cfg.sample_rate(), RATE);
    let mut mono = vec![];
    let mut take = move |frames: &mut dyn Iterator<Item = f32>| {
        mono.clear();
        let mut acc = (0.0, 0);
        for s in frames {
            acc = (acc.0 + s, acc.1 + 1);
            if acc.1 == ch {
                mono.push(acc.0 / ch as f32);
                acc = (0.0, 0);
            }
        }
        let mut out = Vec::with_capacity(mono.len() * 2);
        rs.run(&mono, 1, |s| out.push(s));
        tx.try_send(out).ok();
    };
    let err = on_error("microfone", lost);
    let c = cfg.config();
    use cpal::SampleFormat as F;
    let s = match cfg.sample_format() {
        F::F32 => dev.build_input_stream(c, move |d: &[f32], _| take(&mut d.iter().copied()), err, None),
        F::I16 => dev.build_input_stream(c, move |d: &[i16], _| take(&mut d.iter().map(|s| *s as f32 / 32768.0)), err, None),
        F::I32 => dev.build_input_stream(c, move |d: &[i32], _| take(&mut d.iter().map(|s| *s as f32 / 2147483648.0)), err, None),
        f => return Err(anyhow!("formato {f:?} não suportado")),
    }?;
    s.play()?;
    Ok(s)
}

fn open_output(name: &str, mixer: Arc<Mixer>, echo: mpsc::SyncSender<Vec<f32>>, lost: Arc<AtomicBool>) -> Result<cpal::Stream> {
    let host = cpal::default_host();
    let dev = find(name, host.output_devices(), host.default_output_device())?;
    let cfg = dev.default_output_config().context("sem acesso")?;
    let ch = cfg.channels() as usize;
    let mut rs = Resampler::new(RATE, cfg.sample_rate());
    let mut ready = VecDeque::<f32>::new();
    let mut fill = move |frames: usize, put: &mut dyn FnMut(usize, f32)| {
        while ready.len() < frames * 2 {
            let mut b = [0f32; BLOCK * 2];
            mixer.pull(&mut b);
            // O que vai sair no alto-falante é a referência do cancelador de eco.
            echo.try_send(b.chunks_exact(2).map(|s| (s[0] + s[1]) / 2.0).collect()).ok();
            rs.run(&b, 2, |s| ready.push_back(s));
        }
        for f in 0..frames {
            let (l, r) = (ready.pop_front().unwrap(), ready.pop_front().unwrap());
            for c in 0..ch {
                put(f * ch + c, if ch == 1 { (l + r) / 2.0 } else if c == 0 { l } else if c == 1 { r } else { 0.0 });
            }
        }
    };
    let err = on_error("saída de som", lost);
    let c = cfg.config();
    use cpal::SampleFormat as F;
    let s = match cfg.sample_format() {
        F::F32 => dev.build_output_stream(c, move |d: &mut [f32], _| fill(d.len() / ch, &mut |i, s| d[i] = s), err, None),
        F::I16 => dev.build_output_stream(c, move |d: &mut [i16], _| fill(d.len() / ch, &mut |i, s| d[i] = (s * 32767.0) as i16), err, None),
        F::I32 => dev.build_output_stream(c, move |d: &mut [i32], _| fill(d.len() / ch, &mut |i, s| d[i] = (s * 2147483000.0) as i32), err, None),
        f => return Err(anyhow!("formato {f:?} não suportado")),
    }?;
    s.play()?;
    Ok(s)
}

fn process(mic: mpsc::Receiver<Vec<f32>>, echo: mpsc::Receiver<Vec<f32>>, noise: bool, muted: &AtomicBool, mic_level: &AtomicU32, send: &(dyn Fn(Audio, &[u8]) + Send + Sync)) {
    let mut apm = AudioProcessing::builder()
        .config(Config {
            echo_canceller: Some(EchoCanceller::default()),
            noise_suppression: noise.then(NoiseSuppression::default),
            gain_controller2: Some(GainController2::default()),
            ..Default::default()
        })
        .capture_config(ApmStream::new(RATE, 1))
        .render_config(ApmStream::new(RATE, 1))
        .build();
    let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
    enc.set_bitrate(opus::Bitrate::Bits(64_000)).ok();
    enc.set_inband_fec(true).ok();
    enc.set_packet_loss_perc(5).ok();
    enc.set_dtx(true).ok();
    let (mut raw, mut clean) = (VecDeque::<f32>::new(), Vec::with_capacity(BLOCK * 2));
    let mut trash = vec![0f32; BLOCK];
    while let Ok(chunk) = mic.recv() {
        raw.extend(chunk);
        while let Ok(r) = echo.try_recv() {
            apm.process_render_f32(&[&r], &mut [&mut trash]).ok();
        }
        while raw.len() >= BLOCK {
            let src: Vec<f32> = raw.drain(..BLOCK).collect();
            let mut dst = vec![0f32; BLOCK];
            if apm.process_capture_f32(&[&src], &mut [&mut dst]).is_err() {
                dst = src;
            }
            clean.extend(dst);
            if clean.len() == BLOCK * 2 {
                mic_level.store(level(&clean).to_bits(), Relaxed);
                if !muted.load(Relaxed)
                    && let Ok(p) = enc.encode_vec_float(&clean, 1000)
                {
                    send(Audio::Voice, &p);
                }
                clean.clear();
            }
        }
    }
}

/// Som do PC para quem assiste, sem as vozes da própria chamada.
pub struct SystemAudio(#[allow(dead_code)] Arc<AtomicBool>);
impl Drop for SystemAudio {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

#[cfg(not(windows))]
pub fn system_audio(_: Send_) -> Option<SystemAudio> {
    None
}

#[cfg(windows)]
pub fn system_audio(send: Send_) -> Option<SystemAudio> {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    std::thread::spawn(move || {
        if let Err(e) = loopback(&s, &send) {
            tracing::warn!("som do PC: {e}");
        }
    });
    Some(SystemAudio(stop))
}

#[cfg(windows)]
fn loopback(stop: &AtomicBool, send: &Send_) -> Result<(), Box<dyn std::error::Error>> {
    use wasapi::*;
    initialize_mta().ok()?;
    let fmt = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None);
    // `false` = tudo, menos este processo: é o que evita o eco da chamada.
    let mut client = AudioClient::new_application_loopback_client(std::process::id(), false)?;
    client.initialize_client(&fmt, Direction::Capture, StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 }, None)?;
    let event = client.set_get_eventhandle()?;
    let cap = client.get_audiocaptureclient()?;
    let mut enc = opus::Encoder::new(RATE, opus::Channels::Stereo, opus::Application::Audio)?;
    enc.set_bitrate(opus::Bitrate::Bits(160_000))?;
    client.start_stream()?;
    let mut q = VecDeque::<u8>::new();
    const FRAME: usize = 960 * 2;
    while !stop.load(Relaxed) {
        // Sem som tocando, o Windows não avisa: o tempo limite é normal.
        event.wait_for_event(200).ok();
        while cap.get_next_packet_size()?.unwrap_or(0) > 0 {
            cap.read_from_device_to_deque(&mut q)?;
        }
        while q.len() >= FRAME * 4 {
            let b: Vec<u8> = q.drain(..FRAME * 4).collect();
            let pcm: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
            send(Audio::System, &enc.encode_vec_float(&pcm, 1100)?);
        }
    }
    client.stop_stream()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id() -> EndpointId {
        iroh::SecretKey::from_bytes(&[3; 32]).public()
    }
    fn packets(n: usize) -> Vec<Vec<u8>> {
        let mut e = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
        (0..n).map(|k| e.encode_vec_float(&(0..960).map(|i| ((k * 960 + i) as f32 * 0.05).sin() * 0.5).collect::<Vec<_>>(), 1000).unwrap()).collect()
    }
    fn drain(m: &Mixer) -> f32 {
        let mut b = [0f32; BLOCK * 2];
        m.pull(&mut b);
        level(&b)
    }

    #[test]
    fn espera_o_colchao_e_toca() {
        let m = Mixer::default();
        let p = packets(10);
        m.push(id(), Audio::Voice, 0, &p[0]);
        assert_eq!(drain(&m), 0.0);
        for (i, d) in p.iter().enumerate().skip(1) {
            m.push(id(), Audio::Voice, i as u32, d);
        }
        let loud = (0..15).map(|_| drain(&m)).fold(0.0, f32::max);
        assert!(loud > 0.1, "{loud}");
        assert!(m.speaking(id()));
    }
    #[test]
    fn perda_atraso_e_reinicio_nao_travam() {
        let m = Mixer::default();
        let p = packets(6);
        for s in [0u32, 1, 4, 2, 5, 90_000, u32::MAX, 0, 1] {
            m.push(id(), Audio::Voice, s, &p[s as usize % 6]);
        }
        m.push(id(), Audio::Voice, 2, &[1, 2, 3, 255, 255]);
        assert!(m.tracks.lock().unwrap().values().next().unwrap().queue.len() <= LIMIT);
    }
    #[test]
    fn atraso_acumulado_e_cortado() {
        let m = Mixer::default();
        for (i, d) in packets(60).iter().enumerate() {
            m.push(id(), Audio::Voice, i as u32, d);
        }
        assert!(m.tracks.lock().unwrap().values().next().unwrap().queue.len() <= LIMIT);
    }
    #[test]
    fn ensurdecer_zera_a_saida() {
        let m = Mixer::default();
        m.deafened.store(true, Relaxed);
        for (i, d) in packets(10).iter().enumerate() {
            m.push(id(), Audio::Voice, i as u32, d);
        }
        assert_eq!((0..10).map(|_| drain(&m)).fold(0.0, f32::max), 0.0);
    }
    #[test]
    fn reamostragem_mantem_a_duracao() {
        for (a, b) in [(44_100, 48_000), (48_000, 44_100), (16_000, 48_000), (48_000, 48_000)] {
            let mut r = Resampler::new(a, b);
            let mut n = 0i64;
            for _ in 0..100 {
                r.run(&vec![0.1; a as usize / 100], 1, |_| n += 1);
            }
            assert!((n - b as i64).abs() <= 2, "{a}->{b}: {n}");
        }
    }
}
