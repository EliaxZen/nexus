//! Fila entre o mixer e a placa de som. A placa só copia o que já está pronto; decodificar e tratar
//! acontece em outra thread, então um aparelho lento atrasa um pouco em vez de estalar.
use super::dsp::Resampler;
use super::{BLOCK, Mixer, RATE};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::Thread;
use std::time::Duration;

#[derive(Default)]
pub struct Ring {
    /// Estéreo intercalado, já na taxa da placa.
    q: Mutex<VecDeque<f32>>,
    /// Maior pedido que a placa já fez e folga extra, em quadros.
    ask: AtomicUsize,
    slack: AtomicUsize,
    stop: AtomicBool,
    feeder: OnceLock<Thread>,
}

impl Ring {
    /// Chamado pela placa: entrega `frames` pares (esquerda, direita).
    pub fn take(&self, frames: usize, mut put: impl FnMut(usize, f32, f32)) {
        self.ask.fetch_max(frames, Relaxed);
        let mut q = self.q.lock().unwrap();
        let have = (q.len() / 2).min(frames);
        for i in 0..have {
            let (l, r) = (q.pop_front().unwrap_or(0.0), q.pop_front().unwrap_or(0.0));
            put(i, l, r);
        }
        drop(q);
        for i in have..frames {
            put(i, 0.0, 0.0);
        }
        if have < frames && have > 0 {
            // Faltou no meio de um som: guarda um pouco mais daqui em diante.
            self.slack.fetch_add(240, Relaxed);
        }
        if let Some(t) = self.feeder.get() {
            t.unpark();
        }
    }
    pub fn close(&self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.feeder.get() {
            t.unpark();
        }
    }
    /// Mantém a fila cheia até [`Ring::close`]. O que sai daqui é também a referência do cancelador de eco.
    pub fn feed(self: Arc<Self>, rate: u32, mixer: &Mixer, heard: &mpsc::SyncSender<[f32; BLOCK]>) {
        self.feeder.set(std::thread::current()).ok();
        let mut rs = Resampler::new(RATE, rate, 2);
        let (mut b, mut v) = ([0f32; BLOCK * 2], vec![]);
        while !self.stop.load(Relaxed) {
            let want = self.ask.load(Relaxed) + rate as usize / 100 + self.slack.load(Relaxed).min(rate as usize / 25);
            if self.q.lock().unwrap().len() / 2 >= want {
                std::thread::park_timeout(Duration::from_millis(20));
                continue;
            }
            mixer.pull(&mut b);
            heard.try_send(std::array::from_fn(|i| (b[i * 2] + b[i * 2 + 1]) / 2.0)).ok();
            v.clear();
            rs.run(&b, &mut v);
            self.q.lock().unwrap().extend(&v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_placa_recebe_tudo_sem_buraco_em_qualquer_taxa() {
        for rate in [48_000, 44_100] {
            let (ring, mixer) = (Arc::new(Ring::default()), Arc::new(Mixer::default()));
            mixer.play(vec![0.5; 48_000], 1.0, None);
            let (tx, rx) = mpsc::sync_channel(1000);
            let (r, m) = (ring.clone(), mixer.clone());
            let t = std::thread::spawn(move || r.feed(rate, &m, &tx));
            let mut out = vec![];
            for _ in 0..40 {
                // A placa pede no ritmo dela; aqui, assim que a fila tem o que entregar.
                let full = (0..2000).any(|_| {
                    std::thread::sleep(Duration::from_millis(1));
                    ring.q.lock().unwrap().len() / 2 >= 441
                });
                assert!(full, "a fila parou de encher");
                ring.take(441, |_, l, _| out.push(l));
            }
            ring.close();
            t.join().unwrap();
            assert_eq!(out.len(), 40 * 441);
            let first = out.iter().position(|x| *x > 0.4).unwrap();
            assert!(out[first..].iter().all(|x| *x > 0.4), "{rate}");
            assert!(rx.try_iter().count() > 30);
        }
    }
}
