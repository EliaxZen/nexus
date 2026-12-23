//! As contas de som usadas pelo microfone e pelo alto-falante. Tudo aqui trabalha a 48 kHz.
use super::RATE;
use std::collections::VecDeque;
use std::f32::consts::PI;

/// Decibéis para multiplicador.
pub fn db(x: f32) -> f32 {
    10f32.powf(x / 20.0)
}
pub fn to_db(x: f32) -> f32 {
    20.0 * x.max(1e-6).log10()
}
/// Volume médio (RMS) de um bloco.
pub fn level(s: &[f32]) -> f32 {
    (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt()
}

/// Troca a taxa de amostragem com um filtro sinc: mantém os agudos e não cria o chiado da conta linear.
pub struct Resampler {
    up: usize,
    down: usize,
    ch: usize,
    taps: usize,
    coef: Vec<f32>,
    hist: Vec<f32>,
    phase: usize,
}

impl Resampler {
    pub fn new(from: u32, to: u32, ch: usize) -> Self {
        let gcd = |mut a: usize, mut b: usize| {
            while b > 0 {
                (a, b) = (b, a % b);
            }
            a.max(1)
        };
        let g = gcd(from as usize, to as usize);
        let (up, down) = ((to as usize / g).max(1), (from as usize / g).max(1));
        // Ao reduzir a taxa, o filtro cresce e corta mais cedo para nada dobrar para dentro da faixa.
        let shrink = (down as f64 / up as f64).max(1.0);
        let taps = ((32.0 * shrink).ceil() as usize).next_multiple_of(2);
        let cut = 0.93 / shrink;
        let bessel = |x: f64| (1..25).fold((1.0, 1.0), |(s, t), k| { let t = t * (x / 2.0 / k as f64).powi(2); (s + t, t) }).0;
        let mut coef = Vec::with_capacity(up * taps);
        for p in 0..up {
            let row: Vec<f64> = (0..taps)
                .map(|k| {
                    let x = k as f64 - (taps / 2 - 1) as f64 - p as f64 / up as f64;
                    let w = 1.0 - (x / (taps / 2) as f64).powi(2);
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * cut * x).sin() / (std::f64::consts::PI * cut * x) };
                    if w <= 0.0 { 0.0 } else { sinc * bessel(8.0 * w.sqrt()) }
                })
                .collect();
            let sum: f64 = row.iter().sum();
            coef.extend(row.iter().map(|c| (c / sum) as f32));
        }
        Self { up, down, ch, taps, coef, hist: vec![0.0; (taps / 2 - 1) * ch], phase: 0 }
    }
    /// `input` e `out` com os canais intercalados.
    pub fn run(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.up == self.down {
            return out.extend(input);
        }
        self.hist.extend(input);
        let (n, ch) = (self.taps, self.ch);
        let mut at = 0;
        while (at + n) * ch <= self.hist.len() {
            let h = &self.coef[self.phase * n..][..n];
            for c in 0..ch {
                out.push(h.iter().zip(self.hist[at * ch + c..].iter().step_by(ch)).map(|(w, s)| w * s).sum());
            }
            self.phase += self.down;
            at += self.phase / self.up;
            self.phase %= self.up;
        }
        self.hist.drain(..(at * ch).min(self.hist.len()));
    }
}

/// Filtro de equalização (fórmulas do Audio EQ Cookbook), para até dois canais.
#[derive(Clone)]
pub struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [[f32; 2]; 2],
}
#[derive(Clone, Copy)]
pub enum Shape {
    LowCut,
    HighCut,
    /// Reforça ou corta em volta da frequência.
    Bell,
    Low,
    High,
}
impl Biquad {
    pub fn new(shape: Shape, hz: f32, q: f32, gain_db: f32) -> Self {
        let w = 2.0 * PI * hz / RATE as f32;
        let (s, c) = w.sin_cos();
        let (alpha, a) = (s / (2.0 * q), 10f32.powf(gain_db / 40.0));
        let k = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::LowCut => ((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + alpha, -2.0 * c, 1.0 - alpha),
            Shape::HighCut => ((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0, 1.0 + alpha, -2.0 * c, 1.0 - alpha),
            Shape::Bell => (1.0 + alpha * a, -2.0 * c, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * c, 1.0 - alpha / a),
            Shape::Low => (
                a * ((a + 1.0) - (a - 1.0) * c + k),
                2.0 * a * ((a - 1.0) - (a + 1.0) * c),
                a * ((a + 1.0) - (a - 1.0) * c - k),
                (a + 1.0) + (a - 1.0) * c + k,
                -2.0 * ((a - 1.0) + (a + 1.0) * c),
                (a + 1.0) + (a - 1.0) * c - k,
            ),
            Shape::High => (
                a * ((a + 1.0) + (a - 1.0) * c + k),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
                a * ((a + 1.0) + (a - 1.0) * c - k),
                (a + 1.0) - (a - 1.0) * c + k,
                2.0 * ((a - 1.0) - (a + 1.0) * c),
                (a + 1.0) - (a - 1.0) * c - k,
            ),
        };
        Self { b: [b0 / a0, b1 / a0, b2 / a0], a: [a1 / a0, a2 / a0], z: [[0.0; 2]; 2] }
    }
    pub fn run(&mut self, s: &mut [f32], ch: usize) {
        for (i, x) in s.iter_mut().enumerate() {
            let z = &mut self.z[i % ch];
            let y = self.b[0] * *x + z[0];
            z[0] = self.b[1] * *x - self.a[0] * y + z[1];
            z[1] = self.b[2] * *x - self.a[1] * y;
            *x = y;
        }
        // Restos minúsculos do filtro deixam alguns processadores lentos no silêncio.
        for z in self.z.iter_mut().flatten() {
            if z.abs() < 1e-20 {
                *z = 0.0;
            }
        }
    }
}

/// Segura os picos sem estourar: olha 1,5 ms à frente e abaixa antes de o pico chegar.
/// É o que permite somar vozes e subir o volume até 200% sem distorcer.
pub struct Limiter {
    ch: usize,
    delay: VecDeque<f32>,
    /// Ganho pedido em cada instante da janela e a média deles.
    want: VecDeque<f32>,
    held: VecDeque<f32>,
    sum: f32,
    rel: f32,
}
impl Limiter {
    const LOOK: usize = 72;
    const TOP: f32 = 0.97;
    pub fn new(ch: usize) -> Self {
        Self { ch, delay: vec![0.0; Self::LOOK * ch].into(), want: vec![1.0; Self::LOOK].into(), held: vec![1.0; Self::LOOK].into(), sum: Self::LOOK as f32, rel: 1.0 }
    }
    /// Devolve o menor ganho usado: abaixo de 1, segurou algum pico.
    pub fn run(&mut self, s: &mut [f32]) -> f32 {
        let mut least = 1f32;
        for f in s.chunks_exact_mut(self.ch) {
            let peak = f.iter().fold(0f32, |m, x| m.max(x.abs()));
            // Volta devagar (uns 100 ms) para não "respirar".
            self.rel = (self.rel + (1.0 - self.rel) * 0.0003).min(if peak > Self::TOP { Self::TOP / peak } else { 1.0 });
            self.want.pop_front();
            self.want.push_back(self.rel);
            let min = self.want.iter().fold(1f32, |a, b| a.min(*b));
            self.sum += min - self.held.pop_front().unwrap_or(1.0);
            self.held.push_back(min);
            let g = (self.sum / Self::LOOK as f32).min(1.0);
            least = least.min(g);
            for x in f {
                self.delay.push_back(*x);
                *x = (self.delay.pop_front().unwrap_or(0.0) * g).clamp(-1.0, 1.0);
            }
        }
        // A soma acumula erro de arredondamento; refaz a cada bloco.
        self.sum = self.held.iter().sum();
        least
    }
}

/// Aproxima os sons altos dos baixos: explosão de filme não assusta, sussurro não some.
pub struct Compressor {
    ch: usize,
    env: f32,
    over: f32,
    ratio: f32,
    makeup: f32,
}
impl Compressor {
    pub fn new(ch: usize, over_db: f32, ratio: f32, makeup_db: f32) -> Self {
        Self { ch, env: 0.0, over: over_db, ratio, makeup: db(makeup_db) }
    }
    pub fn run(&mut self, s: &mut [f32]) {
        for f in s.chunks_exact_mut(self.ch) {
            let p = f.iter().fold(0f32, |m, x| m.max(x.abs()));
            // Sobe em 3 ms, desce em 180 ms.
            self.env += (p - self.env) * if p > self.env { 0.007 } else { 0.000_116 };
            let above = (to_db(self.env) - self.over).max(0.0);
            let g = db(-above * (1.0 - 1.0 / self.ratio)) * self.makeup;
            for x in f {
                *x *= g;
            }
        }
    }
}

/// Muda o tom da voz sem mudar a velocidade: duas leituras do mesmo trecho, uma cobrindo a emenda da outra.
pub struct Pitch {
    buf: Vec<f32>,
    write: usize,
    read: f32,
    step: f32,
}
impl Pitch {
    const LEN: usize = 8192;
    /// Trecho repetido, uns 45 ms.
    const WIN: f32 = 2160.0;
    pub fn new(semitones: f32) -> Self {
        Self { buf: vec![0.0; Self::LEN], write: 0, read: 0.0, step: 1.0 - 2f32.powf(semitones / 12.0) }
    }
    fn at(&self, back: f32) -> f32 {
        let p = self.write as f32 - back + Self::LEN as f32;
        let (i, f) = (p as usize, p.fract());
        let (a, b) = (self.buf[i % Self::LEN], self.buf[(i + 1) % Self::LEN]);
        a + (b - a) * f
    }
    pub fn run(&mut self, s: &mut [f32]) {
        for x in s {
            self.write = (self.write + 1) % Self::LEN;
            self.buf[self.write] = *x;
            self.read = (self.read + self.step).rem_euclid(Self::WIN);
            let other = (self.read + Self::WIN / 2.0) % Self::WIN;
            let w = (PI * self.read / Self::WIN).sin().powi(2);
            *x = self.at(self.read + 2.0) * w + self.at(other + 2.0) * (1.0 - w);
        }
    }
}

/// Leva um ganho até outro ao longo do bloco: mudança de volume sem estalo.
pub fn ramp(s: &mut [f32], ch: usize, from: f32, to: f32) {
    let n = (s.len() / ch).max(1) as f32;
    for (i, f) in s.chunks_exact_mut(ch).enumerate() {
        let g = from + (to - from) * (i + 1) as f32 / n;
        for x in f {
            *x *= g;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tone(hz: f32, n: usize, rate: u32) -> Vec<f32> {
        (0..n).map(|i| (i as f32 * 2.0 * PI * hz / rate as f32).sin() * 0.5).collect()
    }
    /// Quanto do sinal está na frequência dada.
    fn power(s: &[f32], hz: f32, rate: u32) -> f32 {
        let (mut a, mut b) = (0.0, 0.0);
        for (i, x) in s.iter().enumerate() {
            let w = i as f32 * 2.0 * PI * hz / rate as f32;
            a += x * w.cos();
            b += x * w.sin();
        }
        (a * a + b * b).sqrt() * 2.0 / s.len() as f32
    }

    #[test]
    fn reamostragem_mantem_a_duracao_e_os_agudos() {
        for (a, b) in [(44_100, 48_000), (48_000, 44_100), (16_000, 48_000), (48_000, 16_000), (48_000, 48_000), (8_000, 48_000), (96_000, 48_000)] {
            let hz = 0.35 * a.min(b) as f32;
            let mut r = Resampler::new(a, b, 1);
            let mut out = vec![];
            for c in tone(hz, a as usize, a).chunks(a as usize / 100) {
                r.run(c, &mut out);
            }
            assert!((out.len() as i64 - b as i64).abs() <= 200, "{a}->{b}: {}", out.len());
            let got = power(&out[2000..], hz, b);
            assert!((got - 0.5).abs() < 0.02, "{a}->{b}: {got}");
        }
    }
    #[test]
    fn reduzir_a_taxa_nao_cria_som_que_nao_existia() {
        let mut out = vec![];
        Resampler::new(48_000, 16_000, 1).run(&tone(13_000.0, 48_000, 48_000), &mut out);
        assert!(level(&out[500..]) < 0.001, "{}", level(&out[500..]));
    }
    #[test]
    fn estereo_nao_mistura_os_lados() {
        let x: Vec<f32> = tone(1000.0, 4800, 44_100).iter().flat_map(|s| [*s, 0.0]).collect();
        let mut out = vec![];
        Resampler::new(44_100, 48_000, 2).run(&x, &mut out);
        assert!(out.iter().skip(1).step_by(2).all(|s| *s == 0.0));
        assert!(level(&out) > 0.2);
    }
    #[test]
    fn limitador_segura_o_pico_e_nao_toca_no_que_cabe() {
        let mut l = Limiter::new(2);
        let mut s: Vec<f32> = tone(300.0, 48_000, 48_000).iter().flat_map(|x| [x * 8.0, x * 8.0]).collect();
        l.run(&mut s);
        assert!(s.iter().all(|x| x.abs() <= 0.98));
        // Onda inteira, não um quadrado achatado: a distorção na terceira harmônica é pequena.
        let left: Vec<f32> = s.iter().step_by(2).copied().skip(24_000).collect();
        assert!(power(&left, 900.0, 48_000) < 0.02, "{}", power(&left, 900.0, 48_000));
        let quiet = tone(300.0, 9600, 48_000);
        let mut q = quiet.clone();
        Limiter::new(1).run(&mut q);
        assert!(q[Limiter::LOOK..].iter().zip(&quiet).all(|(a, b)| (a - b).abs() < 1e-4));
    }
    #[test]
    fn equalizador_reforca_so_a_faixa_pedida() {
        let run = |hz| {
            let mut s = tone(hz, 9600, 48_000);
            Biquad::new(Shape::Low, 200.0, 0.7, 6.0).run(&mut s, 1);
            to_db(level(&s[4800..]) / level(&tone(hz, 9600, 48_000)[4800..]))
        };
        assert!((run(60.0) - 6.0).abs() < 0.7, "{}", run(60.0));
        assert!(run(5000.0).abs() < 0.2);
    }
    #[test]
    fn noturno_aproxima_o_alto_do_baixo() {
        let run = |g: f32| {
            let mut s: Vec<f32> = tone(500.0, 48_000, 48_000).iter().map(|x| x * g).collect();
            Compressor::new(1, -30.0, 3.0, 0.0).run(&mut s);
            to_db(level(&s[24_000..]))
        };
        let diff = run(1.0) - run(0.1);
        assert!((5.0..12.0).contains(&diff), "20 dB viraram {diff}");
    }
    #[test]
    fn tom_da_voz_muda_e_o_volume_fica() {
        let mut s = tone(300.0, 48_000, 48_000);
        Pitch::new(12.0).run(&mut s);
        // Um tom de 300 Hz vira 600 Hz; a emenda espalha um pouco em volta.
        let near: f32 = (-6..=6).map(|k| power(&s, 600.0 + k as f32 * 11.0, 48_000)).fold(0.0, f32::max);
        assert!(near > 4.0 * power(&s, 300.0, 48_000), "{near} {}", power(&s, 300.0, 48_000));
        assert!((0.2..0.5).contains(&level(&s)), "{}", level(&s));
    }
}
