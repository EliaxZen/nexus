//! Recebe o vídeo da pessoa assistida, decodifica fora da thread da tela e entrega só o quadro mais novo.
use crate::{App, MainWindow};
use iroh::EndpointId;
use nexus_core::room::{Audio, Sink, Sound};
use nexus_core::video::{Codec, Decoder, Packet, Picture};
use nexus_core::voice::Mixer;
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Weak};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};

struct Buf(SharedPixelBuffer<Rgba8Pixel>);
impl AsMut<[u8]> for Buf {
    fn as_mut(&mut self) -> &mut [u8] {
        self.0.make_mut_bytes()
    }
}

#[derive(Default)]
pub struct Stats {
    pub frames: AtomicU32,
    pub bytes: AtomicU64,
}

struct Watching {
    id: EndpointId,
    tx: mpsc::Sender<(Codec, Packet)>,
    queued: Arc<AtomicUsize>,
}

pub struct Screen {
    ui: Weak<MainWindow>,
    mixer: Arc<Mixer>,
    watching: Mutex<Option<Watching>>,
    pub stats: Arc<Stats>,
    /// Pede um quadro completo a quem transmite.
    pub ask_key: Mutex<Option<Box<dyn Fn(EndpointId) + Send>>>,
}

impl Screen {
    pub fn new(ui: Weak<MainWindow>, mixer: Arc<Mixer>) -> Arc<Self> {
        Arc::new(Self { ui, mixer, watching: Default::default(), stats: Default::default(), ask_key: Default::default() })
    }
    pub fn watching(&self) -> Option<EndpointId> {
        self.watching.lock().unwrap().as_ref().map(|w| w.id)
    }
    pub fn watch(self: &Arc<Self>, id: Option<EndpointId>) {
        let mut w = self.watching.lock().unwrap();
        if let Some(old) = w.as_ref().filter(|o| Some(o.id) != id) {
            self.mixer.remove_screen(old.id);
        }
        *w = id.map(|id| {
            let (tx, rx) = mpsc::channel();
            let queued = Arc::new(AtomicUsize::new(0));
            let (me, q) = (self.clone(), queued.clone());
            std::thread::Builder::new().name("nexus-video".into()).spawn(move || me.decode(id, rx, &q)).unwrap();
            Watching { id, tx, queued }
        });
    }

    fn decode(self: Arc<Self>, id: EndpointId, rx: mpsc::Receiver<(Codec, Packet)>, queued: &AtomicUsize) {
        // No celular a tela raramente passa disso; reduzir aqui poupa bateria.
        let max = if cfg!(target_os = "android") { (2560, 1440) } else { (7680, 4320) };
        let slot: Arc<Mutex<Option<SharedPixelBuffer<Rgba8Pixel>>>> = Default::default();
        let mut dec: Option<(Codec, Decoder)> = None;
        let mut wait_key = true;
        while let Ok((codec, p)) = rx.recv() {
            // Aparelho lento demais para a transmissão: pula até o próximo quadro completo.
            if queued.fetch_sub(1, Relaxed) > 60 && !p.key {
                if !wait_key {
                    self.key(id);
                }
                wait_key = true;
            }
            if wait_key && !p.key {
                continue;
            }
            wait_key = false;
            if dec.as_ref().is_none_or(|(c, _)| *c != codec) {
                match Decoder::open(codec) {
                    Ok(d) => dec = Some((codec, d)),
                    Err(e) => return tracing::error!("{e:#}"),
                }
            }
            let d = &mut dec.as_mut().unwrap().1;
            match d.decode(&p.data, max, |w, h| Buf(SharedPixelBuffer::new(w, h))) {
                Ok(None) => {}
                Ok(Some(Picture { pixels, .. })) => {
                    self.stats.frames.fetch_add(1, Relaxed);
                    let first = slot.lock().unwrap().replace(pixels.0).is_none();
                    if first {
                        let (s, me) = (slot.clone(), self.clone());
                        self.ui
                            .upgrade_in_event_loop(move |ui| {
                                let Some(b) = s.lock().unwrap().take() else { return };
                                if me.watching() == Some(id) {
                                    let a = ui.global::<App>();
                                    a.set_frame(Image::from_rgba8(b));
                                    a.set_has_frame(true);
                                }
                            })
                            .ok();
                    }
                }
                Err(e) => {
                    tracing::warn!("{e:#}");
                    dec = None;
                    wait_key = true;
                    self.key(id);
                }
            }
        }
    }
    fn key(&self, id: EndpointId) {
        if let Some(f) = &*self.ask_key.lock().unwrap() {
            f(id)
        }
    }
}

impl Sink for Screen {
    fn audio(&self, from: EndpointId, s: Sound) {
        // O som da tela só toca para quem está assistindo a ela.
        if s.kind == Audio::Voice || self.watching() == Some(from) {
            self.mixer.push(from, &s);
        }
    }
    fn video(&self, from: EndpointId, codec: Codec, p: Packet) {
        let w = self.watching.lock().unwrap();
        if let Some(w) = w.as_ref().filter(|w| w.id == from) {
            self.stats.bytes.fetch_add(p.data.len() as u64, Relaxed);
            w.queued.fetch_add(1, Relaxed);
            w.tx.send((codec, p)).ok();
        }
    }
}
