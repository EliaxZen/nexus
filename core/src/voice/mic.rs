//! O caminho da sua voz: limpar, acertar o volume, decidir se vai ao ar, colorir e empacotar.
use super::codec::{self, Decoder, Encoder};
use super::dsp::{Biquad, Compressor, Limiter, Pitch, Resampler, Shape, db, level, ramp};
use super::{BLOCK, Mixer, RATE, Send_};
use crate::room::Audio;
use nnnoiseless::DenoiseState;
use serde::{Deserialize, Serialize};
use sonora::config::{AdaptiveDigital, EchoCanceller, GainController2, HighPassFilter, MaxProcessingRate, NoiseSuppression, Pipeline};
use sonora::{AudioProcessing, Config, StreamConfig as ApmStream};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Clean {
    Off,
    /// Baixa ruído constante, como ventilador. Era o único da versão 0.1.
    Light,
    /// Rede neural que deixa só a voz: tira teclado, louça, TV ao fundo.
    #[default]
    Strong,
}
impl Clean {
    pub const ALL: [Self; 3] = [Self::Off, Self::Light, Self::Strong];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Entry {
    #[default]
    Open,
    /// Só vai ao ar quando você fala.
    Voice,
    /// Só vai ao ar com a tecla ou o botão apertado.
    Push,
}
impl Entry {
    pub const ALL: [Self; 3] = [Self::Open, Self::Voice, Self::Push];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Filter {
    #[default]
    Natural,
    Warm,
    Clear,
    Radio,
    Deep,
    High,
    Robot,
    Cave,
}
impl Filter {
    pub const ALL: [Self; 8] = [Self::Natural, Self::Warm, Self::Clear, Self::Radio, Self::Deep, Self::High, Self::Robot, Self::Cave];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    /// 24 kbps: uns 20 MB por hora, com nota quase igual à normal para fala.
    Saver,
    #[default]
    Normal,
    High,
}
impl Quality {
    pub const ALL: [Self; 3] = [Self::Saver, Self::Normal, Self::High];
}

/// Preferências de quem fala. Mudam na hora, sem reabrir o microfone.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Speak {
    pub volume: f32,
    pub clean: Clean,
    /// Cancelar o eco do alto-falante.
    pub echo: bool,
    /// Volume automático.
    pub auto: bool,
    pub entry: Entry,
    /// No modo por voz: abaixo disto, em dB, nada vai ao ar. `None` = o app decide se é voz.
    pub gate: Option<f32>,
    pub filter: Filter,
    pub quality: Quality,
    /// Som original para instrumentos: estéreo e sem nenhum tratamento.
    pub original: bool,
}
impl Default for Speak {
    fn default() -> Self {
        Self { volume: 1.0, clean: Clean::Strong, echo: true, auto: true, entry: Entry::Open, gate: None, filter: Filter::Natural, quality: Quality::Normal, original: false }
    }
}

/// Algo que a pessoa precisa saber sobre o próprio microfone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Está falando com o microfone desligado.
    Muted = 1,
    /// O microfone abriu, mas só chega silêncio absoluto.
    Silent = 2,
    /// O som já entra estourado.
    Loud = 4,
}

pub const TEST_OFF: u8 = 0;
pub const TEST_RECORDING: u8 = 1;
pub const TEST_PLAYING: u8 = 2;
/// Duração do teste de microfone, em quadros de 20 ms.
const TEST_FRAMES: usize = 200;

/// Ligação entre a tela e o microfone.
#[derive(Default)]
pub struct Talk {
    speak: Mutex<Speak>,
    changed: AtomicU32,
    pub muted: AtomicBool,
    /// Tecla (ou botão) de falar apertada.
    pub push: AtomicBool,
    level: AtomicU32,
    on_air: AtomicBool,
    trouble: AtomicU8,
    test: Arc<AtomicU8>,
}
impl Talk {
    pub fn speak(&self) -> Speak {
        *self.speak.lock().unwrap()
    }
    pub fn set_speak(&self, s: Speak) {
        *self.speak.lock().unwrap() = s;
        self.changed.fetch_add(1, Relaxed);
    }
    /// Altura da voz já tratada (0 a 1, RMS), para o medidor.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Relaxed))
    }
    /// Sua voz está indo para os outros agora?
    pub fn speaking(&self) -> bool {
        self.on_air.load(Relaxed) && self.level() > 0.01
    }
    pub fn trouble(&self) -> Option<Trouble> {
        let t = self.trouble.swap(0, Relaxed);
        [Trouble::Silent, Trouble::Loud, Trouble::Muted].into_iter().find(|x| t & *x as u8 != 0)
    }
    /// Grava alguns segundos e toca de volta, exatamente como os outros ouviriam.
    pub fn start_test(&self) {
        self.test.compare_exchange(TEST_OFF, TEST_RECORDING, Relaxed, Relaxed).ok();
    }
    pub fn stop_test(&self) {
        self.test.store(TEST_OFF, Relaxed);
    }
    pub fn test(&self) -> u8 {
        self.test.load(Relaxed)
    }
    pub(super) fn quiet(&self) {
        self.level.store(0, Relaxed);
        self.on_air.store(false, Relaxed);
        self.stop_test();
    }
    fn warn(&self, t: Trouble) {
        self.trouble.fetch_or(t as u8, Relaxed);
    }
}

fn apm(c: Config) -> AudioProcessing {
    AudioProcessing::builder().config(c).capture_config(ApmStream::new(RATE, 1)).render_config(ApmStream::new(RATE, 1)).build()
}
/// O padrão da biblioteca trabalha a 32 kHz e joga fora os agudos da voz.
fn full_band() -> Pipeline {
    Pipeline { maximum_internal_processing_rate: MaxProcessingRate::Rate48kHz, ..Default::default() }
}

/// O filtro de voz escolhido.
struct Color {
    eq: Vec<Biquad>,
    comp: Option<Compressor>,
    pitch: Option<Pitch>,
    drive: f32,
    /// (atraso em amostras, quanto volta) de cada eco.
    echo: Vec<(usize, f32)>,
    tail: Vec<f32>,
    at: usize,
}
impl Color {
    fn new(f: Filter) -> Self {
        use Shape::*;
        let eq = |v: &[(Shape, f32, f32, f32)]| v.iter().map(|(s, hz, q, g)| Biquad::new(*s, *hz, *q, *g)).collect::<Vec<_>>();
        let mut c = Self { eq: vec![], comp: None, pitch: None, drive: 0.0, echo: vec![], tail: vec![0.0; 16_384], at: 0 };
        match f {
            Filter::Natural => {}
            Filter::Warm => {
                c.eq = eq(&[(Low, 160.0, 0.7, 4.5), (Bell, 380.0, 1.0, -2.0), (High, 7000.0, 0.7, -1.5)]);
                c.comp = Some(Compressor::new(1, -28.0, 2.5, 4.0));
            }
            Filter::Clear => c.eq = eq(&[(LowCut, 110.0, 0.7, 0.0), (Low, 250.0, 0.7, -3.0), (Bell, 3200.0, 0.8, 4.0), (High, 9000.0, 0.7, 3.0)]),
            Filter::Radio => {
                c.eq = eq(&[(LowCut, 380.0, 0.7, 0.0), (LowCut, 380.0, 0.9, 0.0), (HighCut, 2900.0, 0.7, 0.0), (HighCut, 2900.0, 0.9, 0.0)]);
                c.drive = 6.0;
            }
            Filter::Deep => c.pitch = Some(Pitch::new(-4.5)),
            Filter::High => c.pitch = Some(Pitch::new(5.0)),
            // Um eco curtíssimo e forte repete sempre no mesmo tom: a voz perde a melodia.
            Filter::Robot => c.echo = vec![(480, 0.82)],
            Filter::Cave => c.echo = vec![(5_280, 0.30), (8_640, 0.22), (13_920, 0.14)],
        }
        c
    }
    fn run(&mut self, s: &mut [f32]) {
        if let Some(p) = &mut self.pitch {
            p.run(s);
        }
        for f in &mut self.eq {
            f.run(s, 1);
        }
        if let Some(c) = &mut self.comp {
            c.run(s);
        }
        if self.drive > 0.0 {
            for x in s.iter_mut() {
                *x = (*x * self.drive).tanh() * 0.35;
            }
        }
        if !self.echo.is_empty() {
            let n = self.tail.len();
            // O robô troca a voz pelo eco; a caverna soma.
            let robot = self.echo.len() == 1;
            for x in s.iter_mut() {
                let back: f32 = self.echo.iter().map(|(d, g)| self.tail[(self.at + n - d) % n] * g).sum();
                let y = if robot { *x * 0.35 + back } else { *x + back };
                self.tail[self.at] = if y.abs() < 1e-15 { 0.0 } else { y };
                self.at = (self.at + 1) % n;
                *x = y;
            }
        }
    }
}

/// Todo o tratamento, um bloco de 10 ms por vez.
struct Chain {
    cfg: Speak,
    echo: AudioProcessing,
    auto: AudioProcessing,
    voice: Box<DenoiseState<'static>>,
    color: Color,
    limiter: Limiter,
    volume: f32,
}
impl Chain {
    fn new(cfg: Speak) -> Self {
        Self {
            cfg,
            echo: apm(Self::cleaner(&cfg)),
            auto: apm(Self::leveler(&cfg)),
            voice: DenoiseState::new(),
            color: Color::new(cfg.filter),
            limiter: Limiter::new(1),
            volume: cfg.volume,
        }
    }
    fn cleaner(c: &Speak) -> Config {
        Config {
            pipeline: full_band(),
            high_pass_filter: Some(HighPassFilter::default()),
            echo_canceller: c.echo.then(EchoCanceller::default),
            noise_suppression: (c.clean == Clean::Light).then(NoiseSuppression::default),
            ..Default::default()
        }
    }
    fn leveler(c: &Speak) -> Config {
        let gain = GainController2 { adaptive_digital: c.auto.then(AdaptiveDigital::default), ..Default::default() };
        Config { pipeline: full_band(), gain_controller2: Some(gain), ..Default::default() }
    }
    fn change(&mut self, c: Speak) {
        // Só mexe no que mudou: trocar o filtro não faz o cancelador de eco reaprender a sala.
        if (c.echo, c.clean) != (self.cfg.echo, self.cfg.clean) {
            self.echo.apply_config(Self::cleaner(&c));
        }
        if c.auto != self.cfg.auto {
            self.auto.apply_config(Self::leveler(&c));
        }
        if c.filter != self.cfg.filter {
            self.color = Color::new(c.filter);
        }
        self.cfg = c;
    }
    /// O que saiu no alto-falante: referência para achar o eco.
    fn heard(&mut self, s: &[f32; BLOCK]) {
        if self.cfg.echo {
            self.echo.process_render_f32(&[s], &mut [&mut [0f32; BLOCK]]).ok();
        }
    }
    /// Devolve a chance de ser voz (0 a 1), quando a rede neural está em uso.
    fn run(&mut self, s: &mut [f32; BLOCK]) -> Option<f32> {
        let mut t = [0f32; BLOCK];
        let step = |a: &mut AudioProcessing, s: &mut [f32; BLOCK], t: &mut [f32; BLOCK]| {
            if a.process_capture_f32(&[s], &mut [t]).is_ok() {
                std::mem::swap(s, t);
            }
        };
        step(&mut self.echo, s, &mut t);
        let strong = self.cfg.clean == Clean::Strong;
        let sure = (strong || (self.cfg.entry == Entry::Voice && self.cfg.gate.is_none())).then(|| {
            // A rede foi treinada com amostras de 16 bits.
            let big = s.map(|x| x * 32768.0);
            let p = self.voice.process_frame(&mut t, &big);
            if strong {
                *s = t.map(|x| x / 32768.0);
            }
            p
        });
        step(&mut self.auto, s, &mut t);
        self.color.run(s);
        ramp(s, 1, self.volume, self.cfg.volume);
        self.volume = self.cfg.volume;
        self.limiter.run(s);
        sure
    }
}

/// Decide, a cada 10 ms, se a voz vai ao ar.
#[derive(Default)]
struct Gate {
    hold: u32,
    /// Só no modo por voz, um bloco guardado: a porta abre um instante antes da primeira sílaba.
    prev: Vec<f32>,
    gain: f32,
}
impl Gate {
    /// `hold`: blocos que ainda passam depois de fechar. `None` = silêncio já.
    fn run(&mut self, s: &mut Vec<f32>, ch: usize, entry: Entry, open: bool, hold: Option<u32>) -> bool {
        self.hold = match hold {
            None => 0,
            Some(n) if open => n + 1,
            _ => self.hold.saturating_sub(1),
        };
        let to = if self.hold > 0 { 1.0 } else { 0.0 };
        if entry == Entry::Voice {
            std::mem::swap(s, &mut self.prev);
            s.resize(BLOCK * ch, 0.0);
        }
        ramp(s, ch, self.gain, to);
        let on = to > 0.0 || self.gain > 0.0;
        self.gain = to;
        on
    }
}

/// Junta os canais em um. Muitas placas entregam o microfone só do lado esquerdo: aí vale só ele,
/// senão a voz sairia pela metade.
fn one_side(s: &[f32]) -> Option<usize> {
    let e = [0, 1].map(|c| s.iter().skip(c).step_by(2).map(|x| x * x).sum::<f32>());
    if e[1] < e[0] * 1e-3 { Some(0) } else if e[0] < e[1] * 1e-3 { Some(1) } else { None }
}

/// Vigia o microfone para avisar do que a pessoa não tem como perceber.
#[derive(Default)]
struct Watch {
    zero: u32,
    loud: u32,
    muted: u32,
    told: u8,
    rest: u32,
}
impl Watch {
    fn raw(&mut self, s: &[f32], talk: &Talk) {
        let peak = s.iter().fold(0f32, |m, x| m.max(x.abs()));
        self.zero = if peak < 1e-5 { self.zero + 1 } else { 0 };
        self.loud = if peak > 0.99 { self.loud + 20 } else { self.loud.saturating_sub(1) };
        for (hit, t) in [(self.zero > 800, Trouble::Silent), (self.loud > 200, Trouble::Loud)] {
            if hit && self.told & t as u8 == 0 {
                self.told |= t as u8;
                talk.warn(t);
            }
        }
    }
    /// Uns dois segundos de fala com o microfone desligado; depois, um minuto sem repetir.
    fn muted(&mut self, voice: bool, talk: &Talk) {
        self.rest = self.rest.saturating_sub(1);
        self.muted = if voice { self.muted + 2 } else { self.muted.saturating_sub(1) };
        if self.muted > 250 && self.rest == 0 {
            (self.muted, self.rest) = (0, 6000);
            talk.warn(Trouble::Muted);
        }
    }
}

pub(super) fn encoder(c: &Speak, ch: usize) -> Encoder {
    match (c.original, c.quality) {
        (true, _) => Encoder::new(ch, if ch == 2 { 192_000 } else { 128_000 }, true),
        (_, Quality::Saver) => Encoder::new(1, 24_000, false),
        (_, Quality::Normal) => Encoder::new(1, 64_000, false),
        (_, Quality::High) => Encoder::new(1, 128_000, true),
    }
}

/// Roda na própria thread enquanto o microfone estiver aberto. `input` traz `in_ch` canais (1 ou 2).
pub(super) fn work(input: mpsc::Receiver<Vec<f32>>, (in_rate, in_ch): (u32, usize), heard: mpsc::Receiver<[f32; BLOCK]>, talk: &Talk, mixer: &Mixer, send: &Send_) {
    let mut seen = talk.changed.load(Relaxed);
    let mut cfg = talk.speak();
    let mut chain = Chain::new(cfg);
    let mut rs = Resampler::new(in_rate, RATE, in_ch);
    let mut raw = Vec::<f32>::with_capacity(BLOCK * 8);
    let mut ch = if cfg.original { in_ch } else { 1 };
    let mut enc = encoder(&cfg, ch);
    let mut gate = Gate::default();
    let mut plain = Limiter::new(in_ch);
    let mut watch = Watch::default();
    let (mut frame, mut airing) = (Vec::with_capacity(BLOCK * 4), false);
    // Relógio da voz, em amostras: anda também quando nada é enviado, e assim quem ouve sabe que foi pausa.
    let mut at = 0u32;
    let mut last = 0u8;
    let mut tape: Vec<Vec<u8>> = vec![];
    while let Ok(chunk) = input.recv() {
        rs.run(&chunk, &mut raw);
        while let Ok(r) = heard.try_recv() {
            chain.heard(&r);
        }
        if seen != talk.changed.load(Relaxed) {
            seen = talk.changed.load(Relaxed);
            let new = talk.speak();
            let now = if new.original { in_ch } else { 1 };
            if (new.quality, new.original, now) != (cfg.quality, cfg.original, ch) {
                enc = encoder(&new, now);
                ch = now;
                frame.clear();
                gate.prev.clear();
            }
            chain.change(new);
            cfg = new;
        }
        while raw.len() >= BLOCK * in_ch {
            let mut b: Vec<f32> = raw.drain(..BLOCK * in_ch).collect();
            watch.raw(&b, talk);
            let side = if in_ch == 2 { one_side(&b) } else { None };
            let mut sure = None;
            if cfg.original {
                if let Some(s) = side {
                    b.chunks_exact_mut(2).for_each(|f| f.fill(f[s]));
                }
                b.iter_mut().for_each(|x| *x *= cfg.volume);
                plain.run(&mut b);
            } else {
                let mut m = [0f32; BLOCK];
                for (o, f) in m.iter_mut().zip(b.chunks_exact(in_ch)) {
                    *o = side.map_or_else(|| f.iter().sum::<f32>() / in_ch as f32, |s| f[s]);
                }
                sure = chain.run(&mut m);
                b.clear();
                b.extend(m);
            }

            let rms = level(&b);
            let testing = talk.test() == TEST_RECORDING;
            let muted = talk.muted.load(Relaxed);
            let voice = match (cfg.gate, sure) {
                (Some(min), _) => rms > db(min),
                (None, Some(p)) => p > 0.6 && rms > 0.002,
                (None, None) => rms > 0.01,
            };
            watch.muted(muted && !testing && rms > 0.01 && sure.is_none_or(|p| p > 0.8), talk);
            // (aberta agora?, quantos blocos segurar depois)
            let (open, hold) = match cfg.entry {
                Entry::Open => (true, 0),
                Entry::Voice => (voice, 35),
                Entry::Push => (testing || talk.push.load(Relaxed), 20),
            };
            let on = gate.run(&mut b, ch, cfg.entry, open, (testing || !muted).then_some(hold));
            talk.level.store(rms.to_bits(), Relaxed);
            talk.on_air.store(on, Relaxed);
            airing |= on;
            frame.extend(b);
            if frame.len() < BLOCK * 2 * ch {
                continue;
            }
            // Ao calar, dois quadros de silêncio fecham a frase sem o outro lado inventar uma continuação.
            last = if airing { 3 } else { last.saturating_sub(1) };
            if last > 0
                && let Some(p) = enc.encode(&frame)
            {
                if testing {
                    tape.push(p);
                } else {
                    send(Audio::Voice, at, &p);
                }
            } else if testing {
                tape.push(vec![]);
            }
            at = at.wrapping_add(2 * BLOCK as u32);
            frame.clear();
            airing = false;
            if testing && tape.len() >= TEST_FRAMES {
                // Quem testou com o microfone desligado não pode vazar nem o finzinho da gravação.
                (gate.hold, gate.gain, last) = (0, 0.0, 0);
                let pcm = replay(&std::mem::take(&mut tape));
                let state = talk.test.clone();
                state.store(TEST_PLAYING, Relaxed);
                mixer.play(pcm, 1.0, Some(Box::new(move || state.store(TEST_OFF, Relaxed))));
            } else if !testing {
                tape.clear();
            }
        }
    }
}

/// Decodifica a gravação do teste, em mono. Quadro vazio = nada foi enviado naquele instante.
fn replay(tape: &[Vec<u8>]) -> Vec<f32> {
    let ch = tape.iter().map(|p| codec::channels(p)).max().unwrap_or(1);
    let mut dec = Decoder::new(ch);
    let mut b = vec![0i16; 2 * BLOCK * ch];
    let mut out = Vec::with_capacity(tape.len() * 2 * BLOCK);
    for p in tape {
        if p.is_empty() || dec.run(p, &mut b, false).is_none() {
            b.fill(0);
        }
        out.extend(b.chunks_exact(ch).map(|f| f.iter().map(|s| *s as f32).sum::<f32>() / ch as f32 / 32768.0));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    /// Algo com jeito de fala: vogal com harmônicas e sílabas.
    fn speech(amp: f32, secs: usize) -> Vec<f32> {
        (0..secs * RATE as usize)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let f = 140.0 + 18.0 * (TAU * 0.7 * t).sin();
                let v: f32 = (1..16).map(|k| (TAU * f * k as f32 * t).sin() / k as f32).sum();
                v * amp * (0.5 - 0.5 * (TAU * 3.0 * t).cos())
            })
            .collect()
    }
    type Sent = Vec<(u32, Vec<u8>)>;
    fn go(talk: &Arc<Talk>, mixer: &Arc<Mixer>, spec: (u32, usize), blocks: Vec<Vec<f32>>, mut step: impl FnMut(usize)) -> Sent {
        let sent: Arc<Mutex<Sent>> = Default::default();
        let s = sent.clone();
        let send: Send_ = Arc::new(move |_, at, p: &[u8]| s.lock().unwrap().push((at, p.to_vec())));
        // Canal sem folga: cada bloco só entra depois de o anterior ser tratado.
        let (tx, rx) = mpsc::sync_channel(0);
        let (_e, er) = mpsc::sync_channel(4);
        let (t, m) = (talk.clone(), mixer.clone());
        let w = std::thread::spawn(move || work(rx, spec, er, &t, &m, &send));
        for (i, b) in blocks.into_iter().enumerate() {
            step(i);
            tx.send(b).unwrap();
        }
        drop(tx);
        w.join().unwrap();
        std::mem::take(&mut sent.lock().unwrap())
    }
    fn talk(s: Speak) -> Arc<Talk> {
        let t = Talk::default();
        t.set_speak(s);
        Arc::new(t)
    }
    fn cut(v: &[f32], n: usize) -> Vec<Vec<f32>> {
        v.chunks_exact(n).map(<[f32]>::to_vec).collect()
    }
    fn loud(sent: &[(u32, Vec<u8>)]) -> f32 {
        let pcm = replay(&sent.iter().map(|s| s.1.clone()).collect::<Vec<_>>());
        level(&pcm[pcm.len() / 2..])
    }

    #[test]
    fn volume_automatico_levanta_o_microfone_baixo() {
        let level_of = |auto, amp| loud(&go(&talk(Speak { auto, clean: Clean::Off, ..Default::default() }), &Default::default(), (RATE, 1), cut(&speech(amp, 12), BLOCK), |_| {}));
        let (off, on) = (level_of(false, 0.008), level_of(true, 0.008));
        assert!(on > 4.0 * off, "sem: {off} com: {on}");
        // E o microfone que já é alto não vira grito.
        assert!(level_of(true, 0.3) < 0.35);
    }
    #[test]
    fn mudo_nao_manda_nada_e_a_pausa_aparece_no_relogio() {
        let t = talk(Speak { clean: Clean::Off, ..Default::default() });
        let t2 = t.clone();
        let sent = go(&t, &Default::default(), (RATE, 1), cut(&speech(0.2, 4), BLOCK), move |i| match i {
            100 => t2.muted.store(true, Relaxed),
            300 => t2.muted.store(false, Relaxed),
            _ => {}
        });
        assert!((100..=106).contains(&sent.len()), "{}", sent.len());
        let gap = sent.windows(2).map(|w| w[1].0 - w[0].0).max().unwrap();
        assert!((90 * 960..=100 * 960).contains(&gap), "{gap}");
    }
    #[test]
    fn apertar_para_falar_segura_o_fim_da_frase() {
        let t = talk(Speak { entry: Entry::Push, clean: Clean::Off, ..Default::default() });
        let t2 = t.clone();
        let sent = go(&t, &Default::default(), (RATE, 1), cut(&speech(0.2, 4), BLOCK), move |i| t2.push.store((100..200).contains(&i), Relaxed));
        // 1 s apertado + 200 ms de folga + dois quadros de silêncio.
        assert!((58..=66).contains(&sent.len()), "{}", sent.len());
        assert!(!t.speaking());
    }
    #[test]
    fn por_voz_so_vai_ao_ar_quem_passa_do_limite() {
        let run = |amp| go(&talk(Speak { entry: Entry::Voice, gate: Some(-40.0), auto: false, clean: Clean::Off, ..Default::default() }), &Default::default(), (RATE, 1), cut(&speech(amp, 3), BLOCK), |_| {}).len();
        assert_eq!(run(0.004), 0);
        assert!(run(0.2) > 140);
    }
    #[test]
    fn placa_que_so_usa_o_lado_esquerdo_nao_perde_metade_do_volume() {
        let v = speech(0.2, 3);
        let cfg = Speak { auto: false, clean: Clean::Off, echo: false, ..Default::default() };
        let mono = loud(&go(&talk(cfg), &Default::default(), (RATE, 1), cut(&v, BLOCK), |_| {}));
        let left: Vec<f32> = v.iter().flat_map(|x| [*x, 0.0]).collect();
        let got = loud(&go(&talk(cfg), &Default::default(), (RATE, 2), cut(&left, BLOCK * 2), |_| {}));
        assert!((got / mono - 1.0).abs() < 0.1, "{got} {mono}");
        // No som original, ela chega nos dois ouvidos.
        let sent = go(&talk(Speak { original: true, ..cfg }), &Default::default(), (RATE, 2), cut(&left, BLOCK * 2), |_| {});
        assert_eq!(codec::channels(&sent[50].1), 2);
        let mono = loud(&go(&talk(Speak { original: true, ..cfg }), &Default::default(), (RATE, 1), cut(&v, BLOCK), |_| {}));
        assert!((loud(&sent) / mono - 1.0).abs() < 0.05, "{} {mono}", loud(&sent));
    }
    #[test]
    fn teste_grava_toca_de_volta_e_nao_manda_para_ninguem() {
        let (t, m) = (talk(Speak { clean: Clean::Off, ..Default::default() }), Arc::new(Mixer::default()));
        t.muted.store(true, Relaxed);
        t.start_test();
        let sent = go(&t, &m, (RATE, 1), cut(&speech(0.2, 5), BLOCK), |_| {});
        assert!(sent.is_empty(), "{}", sent.len());
        assert_eq!(t.test(), TEST_PLAYING);
        let mut top = 0f32;
        for _ in 0..450 {
            let mut b = [0f32; BLOCK * 2];
            m.pull(&mut b);
            top = top.max(level(&b));
        }
        assert!(top > 0.05, "{top}");
        assert_eq!(t.test(), TEST_OFF);
    }
    #[test]
    fn avisa_de_microfone_mudo_e_de_quem_fala_desligado() {
        let t = talk(Speak { clean: Clean::Off, ..Default::default() });
        go(&t, &Default::default(), (RATE, 1), vec![vec![0.0; BLOCK]; 900], |_| {});
        assert_eq!(t.trouble(), Some(Trouble::Silent));
        assert_eq!(t.trouble(), None);
        t.muted.store(true, Relaxed);
        go(&t, &Default::default(), (RATE, 1), cut(&speech(0.3, 5), BLOCK), |_| {});
        assert_eq!(t.trouble(), Some(Trouble::Muted));
    }
    #[test]
    fn filtros_e_qualidades_funcionam_em_qualquer_placa() {
        for (i, filter) in Filter::ALL.into_iter().enumerate() {
            let quality = Quality::ALL[i % 3];
            let spec = [(RATE, 1), (44_100, 2), (16_000, 1), (96_000, 2)][i % 4];
            let v: Vec<f32> = speech(0.25, 3).iter().flat_map(|x| vec![*x; spec.1]).collect();
            let sent = go(&talk(Speak { filter, quality, clean: Clean::Off, ..Default::default() }), &Default::default(), spec, cut(&v, spec.0 as usize / 100 * spec.1), |_| {});
            assert!(!sent.is_empty(), "{filter:?}");
            let l = loud(&sent);
            assert!((0.02..0.6).contains(&l), "{filter:?} {spec:?}: {l}");
        }
    }
    #[test]
    fn trocar_de_opcao_no_meio_nao_quebra() {
        let t = talk(Speak::default());
        let t2 = t.clone();
        let sent = go(&t, &Default::default(), (RATE, 2), cut(&speech(0.2, 6).iter().flat_map(|x| [*x; 2]).collect::<Vec<_>>(), BLOCK * 2), move |i| {
            let s = Speak::default();
            match i {
                100 => t2.set_speak(Speak { original: true, ..s }),
                200 => t2.set_speak(Speak { quality: Quality::High, clean: Clean::Light, ..s }),
                300 => t2.set_speak(Speak { filter: Filter::Robot, echo: false, auto: false, ..s }),
                400 => t2.set_speak(Speak { volume: 0.0, ..s }),
                _ => {}
            }
        });
        assert!(sent.len() > 290);
        assert!(sent.iter().any(|p| codec::channels(&p.1) == 2));
    }
}
