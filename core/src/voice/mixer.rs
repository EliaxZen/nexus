//! Tudo que você ouve: cada voz e o som da tela no volume que você escolheu, somados sem estourar.
use super::codec;
use super::dsp::{Biquad, Compressor, Limiter, Shape, db, level, ramp, to_db};
use super::{BLOCK, RATE};
use crate::room::{Audio, Sound};
use iroh::EndpointId;
use neteq::api::{AudioFrame, Config, NetEq, RtpHeader, RtpPacketInfo, SdpAudioFormat};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// O volume de uma pessoa, só para você. Fica guardado entre as conversas.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    /// 1 = 100%, até 2.
    pub voice: f32,
    /// O som da tela que ela transmite.
    pub screen: f32,
    pub muted: bool,
}
impl Default for Person {
    fn default() -> Self {
        Self { voice: 1.0, screen: 1.0, muted: false }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tone {
    #[default]
    Natural,
    Bass,
    Voice,
    /// Aproxima os sons altos dos baixos.
    Night,
}
impl Tone {
    pub const ALL: [Self; 4] = [Self::Natural, Self::Bass, Self::Voice, Self::Night];
}

/// Quanto esperar por pacotes atrasados: mais espera corta menos, menos espera responde antes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Delay {
    #[default]
    Auto,
    Low,
    Steady,
}
impl Delay {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Low, Self::Steady];
}

/// Quanto o som da tela abaixa quando alguém fala, em decibéis.
pub const DUCK: [f32; 4] = [0.0, 6.0, 12.0, 20.0];

/// Preferências de quem ouve. Mudam na hora, sem cortar a conversa.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Listen {
    pub volume: f32,
    /// Deixa todas as vozes na mesma altura.
    pub even: bool,
    /// Posição em [`DUCK`].
    pub duck: usize,
    pub tone: Tone,
    /// Cada pessoa vem de um lado.
    pub spatial: bool,
    pub mono: bool,
    pub delay: Delay,
}
impl Default for Listen {
    fn default() -> Self {
        Self { volume: 1.0, even: true, duck: 0, tone: Tone::Natural, spatial: false, mono: false, delay: Delay::Auto }
    }
}

/// Como está chegando o som de uma pessoa.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Heard {
    /// Espera atual para cobrir a variação da rede.
    pub wait_ms: u32,
    /// Pacotes que não chegaram no último segundo, em %, antes de qualquer recuperação.
    pub lost: u8,
}

/// Quais números já chegaram. Serve para usar só a cópia de segurança do que faltou e para medir a perda.
#[derive(Default)]
struct Seen {
    last: Option<u32>,
    /// Bit k = o número `last - k` chegou.
    bits: u64,
    expected: u32,
    got: u32,
}
enum Fresh {
    New,
    Old,
    /// O contador voltou: a pessoa reabriu o app.
    Restart,
}
impl Seen {
    fn check(&mut self, seq: u32, copy: bool) -> Fresh {
        let Some(last) = self.last else {
            (self.last, self.bits, self.expected, self.got) = (Some(seq), 1, 1, 1);
            return Fresh::New;
        };
        let step = seq.wrapping_sub(last) as i32;
        if !(-64..=3000).contains(&step) {
            return Fresh::Restart;
        }
        if step > 0 {
            self.last = Some(seq);
            self.bits = if step < 64 { self.bits << step | 1 } else { 1 };
            self.expected += step as u32;
        } else {
            let bit = 1u64.checked_shl(-step as u32).unwrap_or(0);
            if bit == 0 || self.bits & bit != 0 {
                return Fresh::Old;
            }
            self.bits |= bit;
        }
        if !copy {
            self.got += 1;
        }
        Fresh::New
    }
    /// % de perda desde a última consulta. Poucos pacotes não dizem nada.
    fn lost(&mut self) -> Option<u8> {
        if self.expected < 25 {
            return None;
        }
        let p = 100 * self.expected.saturating_sub(self.got) / self.expected;
        (self.expected, self.got) = (0, 0);
        Some(p as u8)
    }
}

/// Mede a altura de uma voz enquanto ela fala e devolve o ganho que a deixa igual às outras.
#[derive(Default)]
struct Even {
    avg: f32,
    n: f32,
    gain: f32,
}
impl Even {
    /// A altura que o volume automático do microfone também busca.
    const TARGET: f32 = -23.0;
    fn run(&mut self, rms: f32) -> f32 {
        let d = to_db(rms);
        if d > -55.0 {
            // As pausas entre as palavras quase não contam; senão a voz seria empurrada para cima nelas.
            let k = if self.n < 1.0 || d > self.avg - 12.0 { (1.0 / (self.n + 1.0)).max(0.008) } else { 0.001 };
            self.avg += (d - self.avg) * k;
            self.n += 1.0;
            let want = (Self::TARGET - self.avg).clamp(-10.0, 15.0);
            self.gain += (want - self.gain).clamp(-0.2, 0.06);
        }
        db(self.gain)
    }
}

struct Track {
    net: NetEq,
    ch: usize,
    frame: AudioFrame,
    seen: Seen,
    /// Só para as versões 0.1: (número, hora) do último pacote e o quanto a linha do tempo já pulou.
    old: Option<(u32, Instant)>,
    skip: u32,
    even: Even,
    gain: [f32; 2],
    level: f32,
    /// Por quantos blocos ainda conta como falando.
    talk: u8,
    lost: u8,
}

impl Track {
    fn new(kind: Audio, ch: usize, delay: Delay) -> Self {
        let screen = kind == Audio::System;
        let mut cfg = Config { enable_fast_accelerate: true, max_delay_ms: 500, ..Default::default() };
        (cfg.delay_manager.quantile, cfg.min_delay_ms) = match delay {
            // Música estica pior que voz: um pouco mais de folga evita mexer nela.
            Delay::Auto if screen => (0.97, 40),
            Delay::Auto => (0.95, 0),
            Delay::Low => (0.85, 0),
            Delay::Steady => (0.97, 100),
        };
        let mut net = NetEq::builder(cfg).decoder_factory(Arc::new(codec::Factory)).build();
        net.register_payload_type(0, &SdpAudioFormat::new("opus", RATE as i32, ch));
        Self {
            net,
            ch,
            frame: AudioFrame::new(),
            seen: Seen::default(),
            old: None,
            skip: 0,
            even: Even::default(),
            gain: [0.0; 2],
            level: 0.0,
            talk: 0,
            lost: 0,
        }
    }

    /// As versões 0.1 só numeram os pacotes, e a conta para com o microfone desligado. Uma pausa longa
    /// vira um salto na linha do tempo; senão pareceria um atraso enorme da rede.
    fn stamp(&mut self, seq: u32, now: Instant) -> u32 {
        if let Some((s, t)) = self.old {
            let late = now.saturating_duration_since(t).as_millis() as i64 - seq.wrapping_sub(s) as i32 as i64 * 20;
            if late > 400 {
                self.skip = self.skip.wrapping_add((late / 20) as u32 * 960);
            }
        }
        if self.old.is_none_or(|(s, _)| seq.wrapping_sub(s) as i32 > 0) {
            self.old = Some((seq, now));
        }
        seq.wrapping_mul(960).wrapping_add(self.skip)
    }

    fn insert(&mut self, s: &Sound, now: Instant) {
        let timestamp = s.at.unwrap_or_else(|| self.stamp(s.seq, now));
        let h = RtpHeader { sequence_number: s.seq as u16, timestamp, ..Default::default() };
        self.net.insert_packet(&h, &s.opus, RtpPacketInfo::new(&h, None)).ok();
    }

    /// Os próximos 10 ms, em estéreo.
    fn next(&mut self, out: &mut [f32; BLOCK * 2]) {
        let ok = self.net.get_audio(&mut self.frame, None).is_ok();
        let d = self.frame.data();
        if !ok || d.len() != BLOCK * self.ch {
            return out.fill(0.0);
        }
        for (o, s) in out.chunks_exact_mut(2).zip(d.chunks_exact(self.ch)) {
            o[0] = s[0] as f32 / 32768.0;
            o[1] = s[self.ch - 1] as f32 / 32768.0;
        }
    }
}

/// Um som que toca uma vez: aviso ou teste de microfone.
struct Shot {
    pcm: Vec<f32>,
    at: usize,
    gain: f32,
    done: Option<Box<dyn FnOnce() + Send>>,
}

/// O que se aplica à soma de tudo.
struct Bus {
    tone: Tone,
    eq: Vec<Biquad>,
    night: Option<Compressor>,
    limiter: Limiter,
    duck: f32,
    duck_hold: u8,
    volume: f32,
}
impl Default for Bus {
    fn default() -> Self {
        Self { tone: Tone::Natural, eq: vec![], night: None, limiter: Limiter::new(2), duck: 1.0, duck_hold: 0, volume: 1.0 }
    }
}

/// Junta o áudio de todo mundo. A rede alimenta, a placa de som consome.
#[derive(Default)]
pub struct Mixer {
    /// Ordenado: no som espacial cada um fica sempre do mesmo lado.
    tracks: Mutex<BTreeMap<(EndpointId, Audio), Track>>,
    people: Mutex<HashMap<EndpointId, Person>>,
    listen: Mutex<Listen>,
    bus: Mutex<Bus>,
    shots: Mutex<Vec<Shot>>,
    pub deafened: AtomicBool,
}

impl Mixer {
    pub fn listen(&self) -> Listen {
        *self.listen.lock().unwrap()
    }
    pub fn set_listen(&self, l: Listen) {
        let old = std::mem::replace(&mut *self.listen.lock().unwrap(), l);
        if old.delay != l.delay {
            // O colchão recomeça com a regra nova.
            self.tracks.lock().unwrap().clear();
        }
    }
    pub fn person(&self, id: EndpointId) -> Person {
        self.people.lock().unwrap().get(&id).copied().unwrap_or_default()
    }
    pub fn set_person(&self, id: EndpointId, p: Person) {
        self.people.lock().unwrap().insert(id, p);
    }

    pub fn push(&self, id: EndpointId, s: &Sound) {
        self.push_at(id, s, Instant::now());
    }
    fn push_at(&self, id: EndpointId, s: &Sound, now: Instant) {
        if codec::samples(&s.opus) == 0 {
            return;
        }
        let ch = if s.kind == Audio::System { 2 } else { codec::channels(&s.opus) };
        let delay = self.listen().delay;
        let mut tracks = self.tracks.lock().unwrap();
        let t = tracks.entry((id, s.kind)).or_insert_with(|| Track::new(s.kind, ch, delay));
        // A pessoa passou a mandar em estéreo ("som original").
        if ch > t.ch {
            *t = Track::new(s.kind, ch, delay);
        }
        match t.seen.check(s.seq, s.copy) {
            Fresh::Old => return,
            Fresh::New => {}
            Fresh::Restart => {
                *t = Track::new(s.kind, t.ch, delay);
                t.seen.check(s.seq, s.copy);
            }
        }
        t.insert(s, now);
    }

    /// Soma um bloco de 10 ms, estéreo a 48 kHz.
    pub fn pull(&self, out: &mut [f32; BLOCK * 2]) {
        let l = self.listen();
        let deaf = self.deafened.load(Relaxed);
        let (mut screen, mut b) = ([0f32; BLOCK * 2], [0f32; BLOCK * 2]);
        out.fill(0.0);
        let mut talking = false;
        {
            let people = self.people.lock().unwrap();
            let mut tracks = self.tracks.lock().unwrap();
            let voices = tracks.keys().filter(|k| k.1 == Audio::Voice).count();
            let mut place = 0;
            for ((id, kind), t) in tracks.iter_mut() {
                t.next(&mut b);
                let p = people.get(id).copied().unwrap_or_default();
                let voice = *kind == Audio::Voice;
                let rms = level(&b);
                let even = if voice && l.even { t.even.run(rms) } else { 1.0 };
                t.level = rms * even;
                // Segura um pouco: a borda não pisca a cada sílaba.
                t.talk = if t.level > 0.01 { 25 } else { t.talk.saturating_sub(1) };
                let volume = if deaf || (voice && p.muted) { 0.0 } else if voice { p.voice * even } else { p.screen };
                let side = if voice && l.spatial && voices > 1 { 1.4 * place as f32 / (voices - 1) as f32 - 0.7 } else { 0.0 };
                place += voice as usize;
                let turn = (side + 1.0) * std::f32::consts::FRAC_PI_4;
                let want = [volume * turn.cos() * std::f32::consts::SQRT_2, volume * turn.sin() * std::f32::consts::SQRT_2];
                let bus = if voice { &mut *out } else { &mut screen };
                for c in 0..2 {
                    let step = (want[c] - t.gain[c]) / BLOCK as f32;
                    for (i, (o, s)) in bus.iter_mut().skip(c).step_by(2).zip(b.iter().skip(c).step_by(2)).enumerate() {
                        *o += s * (t.gain[c] + step * (i + 1) as f32);
                    }
                }
                t.gain = want;
                talking |= voice && !p.muted && t.talk > 0;
            }
        }
        let mut bus = self.bus.lock().unwrap();
        let bus = &mut *bus;

        // Alguém fala: o som da tela abaixa logo e volta com calma.
        bus.duck_hold = if talking { 40 } else { bus.duck_hold.saturating_sub(1) };
        let want = if bus.duck_hold > 0 { db(-DUCK[l.duck.min(DUCK.len() - 1)]) } else { 1.0 };
        let next = bus.duck + (want - bus.duck) * if want < bus.duck { 0.12 } else { 0.03 };
        ramp(&mut screen, 2, bus.duck, next);
        bus.duck = next;
        for (o, s) in out.iter_mut().zip(&screen) {
            *o += s;
        }

        if bus.tone != l.tone {
            bus.tone = l.tone;
            bus.eq = match l.tone {
                Tone::Natural => vec![],
                Tone::Bass => vec![Biquad::new(Shape::Low, 110.0, 0.7, 6.0)],
                Tone::Voice => vec![Biquad::new(Shape::Low, 220.0, 0.7, -5.0), Biquad::new(Shape::Bell, 2800.0, 0.8, 4.0)],
                Tone::Night => vec![Biquad::new(Shape::Low, 120.0, 0.7, -4.0)],
            };
            bus.night = (l.tone == Tone::Night).then(|| Compressor::new(2, -32.0, 3.0, 9.0));
        }
        for f in &mut bus.eq {
            f.run(out, 2);
        }
        if let Some(n) = &mut bus.night {
            n.run(out);
        }

        // Avisos tocam mesmo com o som da chamada desligado.
        let mut ended = vec![];
        self.shots.lock().unwrap().retain_mut(|s| {
            for (o, x) in out.chunks_exact_mut(2).zip(&s.pcm[s.at..]) {
                o[0] += x * s.gain;
                o[1] += x * s.gain;
            }
            s.at = (s.at + BLOCK).min(s.pcm.len());
            if s.at == s.pcm.len() {
                ended.extend(s.done.take());
            }
            s.at < s.pcm.len()
        });
        for f in ended {
            f();
        }

        ramp(out, 2, bus.volume, l.volume);
        bus.volume = l.volume;
        bus.limiter.run(out);
        if l.mono {
            for f in out.chunks_exact_mut(2) {
                f.fill((f[0] + f[1]) / 2.0);
            }
        }
    }

    /// Toca um som uma vez, mono, por cima da conversa.
    pub fn play(&self, pcm: Vec<f32>, gain: f32, done: Option<Box<dyn FnOnce() + Send>>) {
        let mut shots = self.shots.lock().unwrap();
        // Vários avisos juntos viram barulho: ficam os mais novos.
        if shots.len() >= 4 {
            shots.remove(0);
        }
        shots.push(Shot { pcm, at: 0, gain, done });
    }

    /// Corta os sons avulsos que ainda tocam.
    pub fn hush(&self) {
        self.shots.lock().unwrap().clear();
    }
    /// Nenhum som avulso tocando?
    pub fn idle(&self) -> bool {
        self.shots.lock().unwrap().is_empty()
    }
    pub fn remove(&self, id: EndpointId) {
        self.tracks.lock().unwrap().retain(|(i, _), _| *i != id);
    }
    /// Parou de assistir: a tela volta do zero da próxima vez.
    pub fn remove_screen(&self, id: EndpointId) {
        self.tracks.lock().unwrap().remove(&(id, Audio::System));
    }
    pub fn speaking(&self, id: EndpointId) -> bool {
        self.tracks.lock().unwrap().get(&(id, Audio::Voice)).is_some_and(|t| t.talk > 0)
    }
    /// Uma vez por segundo.
    pub fn heard(&self, id: EndpointId) -> Option<Heard> {
        let mut tracks = self.tracks.lock().unwrap();
        let t = tracks.get_mut(&(id, Audio::Voice))?;
        t.lost = t.seen.lost().unwrap_or(t.lost);
        Some(Heard { wait_ms: t.net.filtered_current_delay_ms().max(0) as u32, lost: t.lost })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn id(n: u8) -> EndpointId {
        iroh::SecretKey::from_bytes(&[n; 32]).public()
    }
    fn tone(hz: f32, amp: f32, blocks: usize) -> Vec<Vec<f32>> {
        (0..blocks).map(|k| (0..960).map(|i| ((k * 960 + i) as f32 * std::f32::consts::TAU * hz / 48_000.0).sin() * amp).collect()).collect()
    }
    fn packets(hz: f32, amp: f32, n: usize) -> Vec<bytes::Bytes> {
        let mut e = codec::Encoder::new(1, 64_000, false);
        tone(hz, amp, n).iter().map(|b| e.encode(b).unwrap().into()).collect()
    }
    fn voice(seq: u32, opus: &bytes::Bytes) -> Sound {
        Sound { kind: Audio::Voice, seq, at: Some(seq.wrapping_mul(960)), copy: false, opus: opus.clone() }
    }
    fn screen(seq: u32, opus: &bytes::Bytes) -> Sound {
        Sound { kind: Audio::System, ..voice(seq, opus) }
    }
    /// Entrega no ritmo real (um pacote a cada dois blocos) e devolve o volume de cada bloco.
    fn run(m: &Mixer, n: usize, mut give: impl FnMut(&Mixer, usize)) -> Vec<f32> {
        let mut out = vec![];
        for i in 0..n {
            give(m, i);
            for _ in 0..2 {
                let mut b = [0f32; BLOCK * 2];
                m.pull(&mut b);
                out.push(level(&b));
            }
        }
        out
    }
    fn mean(v: &[f32]) -> f32 {
        v.iter().sum::<f32>() / v.len() as f32
    }
    fn plain() -> Mixer {
        let m = Mixer::default();
        m.set_listen(Listen { even: false, ..Default::default() });
        m
    }

    #[test]
    fn toca_e_marca_quem_fala() {
        let (m, p) = (plain(), packets(300.0, 0.3, 60));
        let v = run(&m, 60, |m, i| m.push(id(1), &voice(i as u32, &p[i])));
        assert!((mean(&v[60..]) - 0.21).abs() < 0.03, "{}", mean(&v[60..]));
        assert!(m.speaking(id(1)));
        assert!(!m.speaking(id(2)));
        let h = m.heard(id(1)).unwrap();
        assert_eq!(h.lost, 0);
        assert!(h.wait_ms < 100, "{h:?}");
    }
    #[test]
    fn volume_e_silencio_valem_so_para_aquela_pessoa() {
        let p = packets(300.0, 0.2, 60);
        let one = |a: Person, b: Person| {
            let m = plain();
            m.set_person(id(1), a);
            m.set_person(id(2), b);
            mean(&run(&m, 60, |m, i| m.push(id(1), &voice(i as u32, &p[i])))[60..])
        };
        let (full, mute) = (Person::default(), Person { muted: true, ..Default::default() });
        let normal = one(full, mute);
        assert!((one(Person { voice: 0.5, ..full }, full) / normal - 0.5).abs() < 0.05);
        assert!((one(Person { voice: 2.0, ..full }, full) / normal - 2.0).abs() < 0.1);
        assert_eq!(one(mute, full), 0.0);
    }
    #[test]
    fn voz_e_som_da_tela_tem_volumes_separados() {
        let p = packets(300.0, 0.2, 60);
        let m = plain();
        m.set_person(id(1), Person { voice: 0.0, screen: 0.5, muted: false });
        let v = run(&m, 60, |m, i| {
            m.push(id(1), &voice(i as u32, &p[i]));
            m.push(id(1), &screen(i as u32, &p[i]));
        });
        assert!((mean(&v[60..]) - 0.0707).abs() < 0.01, "{}", mean(&v[60..]));
        m.remove_screen(id(1));
        assert_eq!(m.tracks.lock().unwrap().len(), 1);
    }
    #[test]
    fn perda_atraso_e_reinicio_nao_travam() {
        let (m, p) = (plain(), packets(300.0, 0.3, 6));
        for s in [0u32, 1, 4, 2, 5, 90_000, u32::MAX, 0, 1] {
            m.push(id(1), &voice(s, &p[s as usize % 6]));
        }
        m.push(id(1), &voice(2, &vec![255u8, 2, 3, 255, 255].into()));
        m.push(id(1), &voice(3, &bytes::Bytes::new()));
        run(&m, 30, |_, _| {});
        // O contador recomeçou e a voz volta a tocar.
        let p = packets(300.0, 0.3, 60);
        let v = run(&m, 60, |m, i| m.push(id(1), &voice(i as u32, &p[i])));
        assert!(mean(&v[60..]) > 0.15);
    }
    #[test]
    fn rajada_atrasada_nao_deixa_a_conversa_atrasada() {
        let (m, p) = (plain(), packets(300.0, 0.3, 700));
        // Meio segundo de rede parada, tudo chega junto, e a rede volta ao normal.
        let v = run(&m, 700, |m, i| match i {
            100..125 => {}
            125 => (100..=125).for_each(|k| m.push(id(1), &voice(k as u32, &p[k]))),
            _ => m.push(id(1), &voice(i as u32, &p[i])),
        });
        assert!(mean(&v[1200..]) > 0.15);
        let h = m.heard(id(1)).unwrap();
        assert!(h.wait_ms < 150, "{h:?}");
    }
    #[test]
    fn copia_de_seguranca_cobre_o_que_faltou_e_a_perda_aparece() {
        let p = packets(300.0, 0.3, 100);
        let go = |copies: bool| {
            let m = plain();
            let v = run(&m, 100, |m, i| {
                if i % 5 == 3 {
                    return;
                }
                if copies && i > 0 {
                    m.push(id(1), &Sound { copy: true, ..voice(i as u32 - 1, &p[i - 1]) });
                }
                m.push(id(1), &voice(i as u32, &p[i]));
            });
            let low = v[80..].iter().fold(1f32, |a, b| a.min(*b));
            (low, m.heard(id(1)).unwrap().lost)
        };
        let (low, lost) = go(true);
        assert!(low > 0.17, "{low}");
        assert_eq!(lost, 20);
        assert_eq!(go(false).1, 20);
    }
    #[test]
    fn versao_antiga_volta_do_mudo_sem_atraso() {
        let (m, p) = (plain(), packets(300.0, 0.3, 400));
        let start = Instant::now();
        let give = |m: &Mixer, seq: usize, ms: u64| m.push_at(id(1), &Sound { at: None, ..voice(seq as u32, &p[seq]) }, start + Duration::from_millis(ms));
        run(&m, 100, |m, i| give(m, i, i as u64 * 20));
        // Um minuto com o microfone desligado; o número do pacote continua de onde parou.
        run(&m, 100, |_, _| {});
        let v = run(&m, 300, |m, i| give(m, 100 + i, 4000 + i as u64 * 20));
        assert!(mean(&v[60..]) > 0.15);
        let h = m.heard(id(1)).unwrap();
        assert!(h.wait_ms < 100, "{h:?}");
    }
    #[test]
    fn igualar_aproxima_a_voz_baixa_da_alta() {
        let go = |amp| {
            let m = Mixer::default();
            let p = packets(300.0, amp, 500);
            mean(&run(&m, 500, |m, i| m.push(id(1), &voice(i as u32, &p[i])))[800..])
        };
        let (low, high) = (go(0.03), go(0.3));
        assert!((0.75..1.3).contains(&(high / low)), "{low} {high}");
    }
    #[test]
    fn som_da_tela_abaixa_quando_alguem_fala_e_volta() {
        let (quiet, p) = (packets(300.0, 0.0, 400), packets(300.0, 0.2, 400));
        let m = plain();
        m.set_listen(Listen { even: false, duck: 3, ..Default::default() });
        m.set_person(id(1), Person { voice: 0.001, ..Default::default() });
        let v = run(&m, 400, |m, i| {
            m.push(id(1), &voice(i as u32, if (100..200).contains(&i) { &p[i] } else { &quiet[i] }));
            m.push(id(2), &screen(i as u32, &p[i]));
        });
        let (before, during, after) = (mean(&v[150..190]), mean(&v[300..380]), mean(&v[700..]));
        assert!((during / before - 0.1).abs() < 0.05, "{before} {during}");
        assert!((after / before - 1.0).abs() < 0.1, "{before} {after}");
    }
    #[test]
    fn espacial_separa_as_vozes_e_mono_junta() {
        let p = packets(300.0, 0.2, 60);
        let sides = |l: Listen| {
            let m = Mixer::default();
            m.set_listen(l);
            m.set_person(id(2), Person { voice: 0.0, ..Default::default() });
            let mut b = [0f32; BLOCK * 2];
            for i in 0..60 {
                m.push(id(1), &voice(i, &p[i as usize]));
                m.push(id(2), &voice(i, &p[i as usize]));
                m.pull(&mut b);
                m.pull(&mut b);
            }
            let side = |c| level(&b.iter().skip(c).step_by(2).copied().collect::<Vec<_>>());
            (side(0), side(1))
        };
        let (l, r) = sides(Listen { even: false, spatial: true, ..Default::default() });
        assert!(l.max(r) > 2.0 * l.min(r), "{l} {r}");
        let (l, r) = sides(Listen { even: false, spatial: true, mono: true, ..Default::default() });
        assert!((l - r).abs() < 1e-6);
    }
    #[test]
    fn dez_vozes_a_duzentos_por_cento_nao_estouram() {
        let (m, p) = (plain(), packets(300.0, 0.6, 40));
        m.set_listen(Listen { even: false, volume: 2.0, ..Default::default() });
        for k in 1..=10 {
            m.set_person(id(k), Person { voice: 2.0, ..Default::default() });
        }
        for i in 0..40 {
            for k in 1..=10 {
                m.push(id(k), &voice(i, &p[i as usize]));
            }
            for _ in 0..2 {
                let mut b = [0f32; BLOCK * 2];
                m.pull(&mut b);
                assert!(b.iter().all(|x| x.is_finite() && x.abs() <= 0.98));
            }
        }
    }
    #[test]
    fn aviso_toca_mesmo_ensurdecido_e_avisa_quando_acaba() {
        let (m, p) = (plain(), packets(300.0, 0.3, 60));
        m.deafened.store(true, Relaxed);
        let v = run(&m, 60, |m, i| m.push(id(1), &voice(i as u32, &p[i])));
        assert_eq!(v.iter().fold(0f32, |a, b| a.max(*b)), 0.0);
        let done = Arc::new(AtomicBool::new(false));
        let d = done.clone();
        m.play(vec![0.3; 1000], 0.5, Some(Box::new(move || d.store(true, Relaxed))));
        assert!(run(&m, 3, |_, _| {})[0] > 0.1);
        assert!(done.load(Relaxed));
        assert!(m.shots.lock().unwrap().is_empty());
    }
}
