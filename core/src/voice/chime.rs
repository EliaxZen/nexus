//! Avisos sonoros feitos por conta, sem arquivo de áudio: quem entrou, quem saiu, microfone ligado…
use super::RATE;
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chime {
    Joined,
    Left,
    MicOn,
    MicOff,
    SoundOn,
    SoundOff,
    ShareOn,
    ShareOff,
    /// "Testar som".
    Sample,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    Soft,
    Bell,
    Wood,
    Retro,
}
impl Theme {
    pub const ALL: [Self; 4] = [Self::Soft, Self::Bell, Self::Wood, Self::Retro];
}

/// Notas de cada aviso: (semitons a partir do lá de 440 Hz, início em ms).
fn notes(c: Chime) -> &'static [(f32, u32)] {
    match c {
        Chime::Joined => &[(3.0, 0), (10.0, 95)],
        Chime::Left => &[(10.0, 0), (3.0, 95)],
        Chime::MicOn => &[(5.0, 0), (12.0, 60)],
        Chime::MicOff => &[(5.0, 0), (0.0, 60)],
        Chime::SoundOn => &[(0.0, 0), (7.0, 60)],
        Chime::SoundOff => &[(0.0, 0), (-5.0, 60)],
        Chime::ShareOn => &[(0.0, 0), (4.0, 80), (7.0, 160), (12.0, 240)],
        Chime::ShareOff => &[(12.0, 0), (7.0, 80), (0.0, 160)],
        Chime::Sample => &[(0.0, 0), (4.0, 150), (7.0, 300), (12.0, 450), (7.0, 600), (12.0, 750)],
    }
}

/// O aviso pronto, mono a 48 kHz.
pub fn render(c: Chime, theme: Theme) -> Vec<f32> {
    tune(notes(c), theme)
}
fn tune(list: &[(f32, u32)], theme: Theme) -> Vec<f32> {
    let rate = RATE as f32;
    // (duração da nota em segundos, volume que soa parecido em todos os temas)
    let (long, amp) = match theme {
        Theme::Soft => (0.32, 0.16),
        Theme::Bell => (0.60, 0.13),
        Theme::Wood => (0.16, 0.26),
        Theme::Retro => (0.10, 0.05),
    };
    let end = list.last().map_or(0, |n| n.1) as f32 / 1000.0 + long;
    let mut out = vec![0f32; (end * rate) as usize + 1];
    for (semi, ms) in list {
        let hz = 440.0 * 2f32.powf(semi / 12.0);
        let from = (*ms as f32 / 1000.0 * rate) as usize;
        for (i, o) in out[from..].iter_mut().take((long * rate) as usize).enumerate() {
            let t = i as f32 / rate;
            let w = TAU * hz * t;
            let fall = |k: f32| (-t * k).exp();
            let s = match theme {
                Theme::Soft => (w.sin() + 0.25 * (2.0 * w).sin() * fall(12.0)) * fall(13.0),
                Theme::Bell => (w + 2.2 * fall(9.0) * (3.5 * w).sin()).sin() * fall(7.0),
                Theme::Wood => (w.sin() + 0.45 * (3.93 * w).sin() * fall(60.0)) * fall(30.0),
                // Onda quadrada com poucas harmônicas: o som de videogame antigo, sem arranhar.
                Theme::Retro => (0..5).map(|k| ((2 * k + 1) as f32 * w).sin() / (2 * k + 1) as f32).sum::<f32>() * 1.6,
            };
            // Entra e sai suave: sem estalo.
            let edge = (t / 0.004).min(1.0) * ((long - t) / 0.02).clamp(0.0, 1.0);
            *o += s * amp * edge;
        }
    }
    out
}

/// Quantas reações existem. O número viaja pela rede: só dá para acrescentar no fim.
pub const REACTIONS: u8 = 8;

/// O som de cada reação, mono a 48 kHz. Desconhecida = silêncio.
pub fn reaction(kind: u8) -> Vec<f32> {
    match kind {
        0 => tune(&[(7.0, 0), (12.0, 80)], Theme::Wood),
        1 => tune(&[(4.0, 0), (9.0, 120), (16.0, 240)], Theme::Soft),
        2 => tune(&[(14.0, 0), (12.0, 90), (14.0, 180), (10.0, 270), (7.0, 360)], Theme::Wood),
        3 => tune(&[(-2.0, 0), (10.0, 110)], Theme::Soft),
        4 => tune(&[(8.0, 0), (7.0, 180), (3.0, 380)], Theme::Soft),
        5 => claps(),
        6 => tune(&[(0.0, 0), (4.0, 70), (7.0, 140), (12.0, 210), (16.0, 280), (19.0, 350)], Theme::Bell),
        7 => tune(&[(0.0, 0), (7.0, 60), (12.0, 120), (19.0, 180)], Theme::Retro),
        _ => vec![],
    }
}

/// Palmas: estalos curtos de ruído, sempre iguais.
fn claps() -> Vec<f32> {
    let mut out = vec![0f32; RATE as usize * 7 / 10];
    let (mut seed, mut last) = (1u32, 0f32);
    for (n, ms) in [0, 95, 180, 275, 360, 455].into_iter().enumerate() {
        for (i, o) in out[ms * RATE as usize / 1000..].iter_mut().take(RATE as usize / 10).enumerate() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
            // Filtro simples que tira o chiado mais agudo.
            last += (noise - last) * 0.35;
            let t = i as f32 / RATE as f32;
            *o += last * (t / 0.001).min(1.0) * (-t * 55.0).exp() * if n % 2 == 0 { 0.34 } else { 0.24 };
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::dsp::level;
    #[test]
    fn toda_reacao_tem_som_proprio_curto_e_sem_estourar() {
        let all: Vec<_> = (0..REACTIONS).map(reaction).collect();
        for (k, s) in all.iter().enumerate() {
            let peak = s.iter().fold(0f32, |m, x| m.max(x.abs()));
            assert!((0.04..0.5).contains(&peak), "{k}: {peak}");
            assert!(s[0].abs() < 0.01 && s.last().unwrap().abs() < 0.01 && s.len() < RATE as usize * 3 / 2, "{k}");
            assert!(all[..k].iter().all(|o| o != s), "{k} repetida");
        }
        assert!(reaction(REACTIONS).is_empty() && reaction(255).is_empty());
    }
    #[test]
    fn todo_aviso_toca_em_todo_tema_sem_estourar_nem_estalar() {
        for t in Theme::ALL {
            for c in [Chime::Joined, Chime::Left, Chime::MicOn, Chime::MicOff, Chime::SoundOn, Chime::SoundOff, Chime::ShareOn, Chime::ShareOff, Chime::Sample] {
                let s = render(c, t);
                let peak = s.iter().fold(0f32, |m, x| m.max(x.abs()));
                assert!((0.02..0.5).contains(&peak), "{c:?} {t:?}: {peak}");
                assert!(s[0].abs() < 0.01 && s.last().unwrap().abs() < 0.01, "{c:?} {t:?}");
                assert!(s.len() < RATE as usize * 2);
            }
            // Os temas têm volume parecido: trocar não assusta.
            let l = level(&render(Chime::Joined, t)[..4800]);
            assert!((0.015..0.12).contains(&l), "{t:?}: {l}");
        }
    }
}
