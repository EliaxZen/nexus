//! Voz: microfone -> limpeza -> Opus -> rede, e o caminho de volta com mixagem.
//!
//! `mic` trata a sua voz, `mixer` junta as dos outros, `io` conversa com as placas de som e os demais
//! são as peças que eles usam. O porquê de cada escolha está em `docs/audio.md`.
pub mod chime;
pub mod codec;
pub mod dsp;
#[cfg_attr(target_os = "android", path = "aaudio.rs")]
#[cfg_attr(not(target_os = "android"), path = "cpal.rs")]
mod io;
pub mod mic;
pub mod mixer;
mod ring;
pub mod system;

pub use chime::Chime;
pub use io::devices;
pub use mic::{Clean, Entry, Filter, Quality, Speak, Talk, Trouble};
pub use mixer::{Delay, Listen, Mixer, Person, Tone};
pub use system::{SystemAudio, system_audio};

use crate::room::Audio;
use ring::Ring;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::time::Duration;

/// Tudo trabalha a 48 kHz; as placas com outra taxa são convertidas na entrada e na saída.
pub const RATE: u32 = 48_000;
/// 10 ms, o bloco de todos os processadores de áudio.
pub const BLOCK: usize = 480;

/// (tipo, hora em amostras, pacote Opus)
pub type Send_ = Arc<dyn Fn(Audio, u32, &[u8]) + Send + Sync>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Devices {
    /// Nome do aparelho; vazio = padrão do sistema.
    pub input: String,
    pub output: String,
    /// Android: abre como ligação, que é o que permite falar no ouvido e pelo microfone do fone Bluetooth.
    pub call: bool,
    /// Só tocar: não abre o microfone.
    pub deaf: bool,
}

/// Microfone e saída abertos. Soltar isto fecha os dois.
pub struct Voice {
    lost: Arc<AtomicBool>,
    talk: Arc<Talk>,
    stop: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Problema ao abrir o microfone ou a saída, para avisar na tela.
    pub problem: Option<String>,
}

impl Voice {
    pub fn start(dev: Devices, mixer: Arc<Mixer>, talk: Arc<Talk>, send: Send_) -> Self {
        let (stop, stopped) = mpsc::channel::<()>();
        let (ready, is_ready) = mpsc::channel();
        let lost = Arc::new(AtomicBool::new(false));
        let (gone, t) = (lost.clone(), talk.clone());
        // Os streams do cpal ficam presos à thread que os criou.
        let thread = std::thread::Builder::new()
            .name("nexus-audio".into())
            .spawn(move || {
                let ring = Arc::new(Ring::default());
                let (mic_tx, mic_rx) = mpsc::sync_channel::<Vec<f32>>(64);
                let (heard_tx, heard_rx) = mpsc::sync_channel::<[f32; BLOCK]>(64);
                let out = io::output(&dev, ring.clone(), gone.clone());
                let inp = if dev.deaf { None } else { Some(io::input(&dev, mic_tx, gone)) };
                let problem = match (&inp, &out) {
                    (Some(Err(e)), _) => {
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
                std::thread::scope(|s| {
                    let rate = out.as_ref().map_or(RATE, |o| o.1);
                    let (r, m) = (ring.clone(), &mixer);
                    std::thread::Builder::new().name("nexus-mixer".into()).spawn_scoped(s, move || r.feed(rate, m, &heard_tx)).unwrap();
                    let (keep, spec) = match inp {
                        Some(Ok((k, rate, ch))) => (Some(k), (rate, ch)),
                        _ => (None, (RATE, 1)),
                    };
                    let (m, t, send) = (&mixer, &t, &send);
                    std::thread::Builder::new().name("nexus-mic".into()).spawn_scoped(s, move || mic::work(mic_rx, spec, heard_rx, t, m, send)).unwrap();
                    stopped.recv().ok();
                    drop((keep, out));
                    ring.close();
                });
            })
            .unwrap();
        let problem = is_ready.recv_timeout(Duration::from_secs(5)).unwrap_or(Some("O som demorou para responder.".into()));
        Self { lost, talk, stop: Some(stop), thread: Some(thread), problem }
    }
    /// O fone saiu ou o sistema trocou de aparelho: é preciso começar de novo.
    pub fn lost(&self) -> bool {
        self.lost.load(Relaxed)
    }
}
impl Drop for Voice {
    /// Espera fechar de verdade: abrir de novo com o microfone ainda preso falha em alguns aparelhos.
    fn drop(&mut self) {
        self.stop = None;
        if let Some(t) = self.thread.take() {
            t.join().ok();
        }
        self.talk.quiet();
    }
}
