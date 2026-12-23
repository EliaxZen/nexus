//! Som do PC (ou só de um programa) para quem assiste à tela, sem as vozes da própria chamada.
use super::Send_;
use super::codec::Encoder;
use crate::room::Audio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;

/// 20 ms em estéreo.
const FRAME: usize = 960 * 2;

/// Empacota o som da tela conforme ele chega. Serve ao Windows e ao Android.
pub struct Feed {
    enc: Encoder,
    pcm: Vec<f32>,
    send: Send_,
    at: u32,
    start: Instant,
}
impl Feed {
    pub fn new(kbps: u32, send: Send_) -> Self {
        Self { enc: Encoder::new(2, kbps as i32 * 1000, true), pcm: vec![], send, at: 0, start: Instant::now() }
    }
    /// `s`: estéreo intercalado a 48 kHz.
    pub fn push(&mut self, s: impl IntoIterator<Item = f32>) {
        if self.pcm.is_empty() {
            // Sem nada tocando, o sistema não entrega som nenhum: o relógio pula a pausa.
            let now = (self.start.elapsed().as_millis() as u32 / 20).wrapping_mul(960);
            if now.wrapping_sub(self.at) as i32 > 960 * 10 {
                self.at = now;
            }
        }
        self.pcm.extend(s);
        while self.pcm.len() >= FRAME {
            if let Some(p) = self.enc.encode(&self.pcm[..FRAME]) {
                (self.send)(Audio::System, self.at, &p);
            }
            self.at = self.at.wrapping_add(960);
            self.pcm.drain(..FRAME);
        }
    }
}

/// Enquanto existir, o som está indo.
pub struct SystemAudio(Arc<AtomicBool>);
impl Drop for SystemAudio {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

#[cfg(not(windows))]
pub fn system_audio(_: u32, _: Option<u32>, _: Send_) -> Option<SystemAudio> {
    None
}

/// `only`: número do processo cujo som deve ir; `None` = o som do PC todo, menos o NEXUS.
#[cfg(windows)]
pub fn system_audio(kbps: u32, only: Option<u32>, send: Send_) -> Option<SystemAudio> {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    std::thread::spawn(move || {
        if let Err(e) = loopback(&s, only, Feed::new(kbps, send)) {
            tracing::warn!("som do PC: {e}");
        }
    });
    Some(SystemAudio(stop))
}

#[cfg(windows)]
fn loopback(stop: &AtomicBool, only: Option<u32>, mut feed: Feed) -> Result<(), Box<dyn std::error::Error>> {
    use wasapi::*;
    initialize_mta().ok()?;
    let fmt = WaveFormat::new(32, 32, SampleType::Float, super::RATE as usize, 2, None);
    // `false` = tudo, menos este processo: é o que evita o eco da chamada. `true` = só ele e os filhos dele
    // (o navegador toca o som num processo separado).
    let risky = crate::diag::risky("transmitir: abrindo o som do PC");
    let mut client = AudioClient::new_application_loopback_client(only.unwrap_or(std::process::id()), only.is_some())?;
    client.initialize_client(&fmt, Direction::Capture, StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 }, None)?;
    let event = client.set_get_eventhandle()?;
    let cap = client.get_audiocaptureclient()?;
    client.start_stream()?;
    drop(risky);
    let mut q = std::collections::VecDeque::<u8>::new();
    while !stop.load(Relaxed) {
        // Sem som tocando, o Windows não avisa: o tempo limite é normal.
        event.wait_for_event(200).ok();
        while cap.get_next_packet_size()?.unwrap_or(0) > 0 {
            cap.read_from_device_to_deque(&mut q)?;
        }
        let whole = q.len() / 8 * 8;
        let b: Vec<u8> = q.drain(..whole).collect();
        feed.push(b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
    }
    client.stop_stream()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    #[test]
    fn pausa_no_som_do_pc_vira_salto_no_relogio() {
        let got: Arc<Mutex<Vec<u32>>> = Default::default();
        let g = got.clone();
        let mut f = Feed::new(160, Arc::new(move |_, at, _: &[u8]| g.lock().unwrap().push(at)));
        f.push(vec![0.1; FRAME * 3 / 2]);
        f.push(vec![0.1; FRAME / 2]);
        std::thread::sleep(std::time::Duration::from_millis(400));
        f.push(vec![0.1; FRAME]);
        let v = got.lock().unwrap().clone();
        assert_eq!(v[..2], [0, 960]);
        assert!((960 * 19..960 * 30).contains(&v[2]), "{v:?}");
    }
}
