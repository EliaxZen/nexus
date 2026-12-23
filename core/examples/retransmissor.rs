//! Mede o atraso com vídeo passando só pelo retransmissor público (precisa de internet).
//! cargo run --release --example retransmissor -- [Mbps] [direto]
use iroh::{EndpointId, SecretKey};
use nexus_core::proto::Profile;
use nexus_core::room::{Audio, Node, Sink};
use nexus_core::video::{Codec, Packet};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Count(AtomicU64, AtomicU64);
static T0: OnceLock<Instant> = OnceLock::new();
impl Sink for Count {
    fn audio(&self, _: EndpointId, _: Audio, _: u32, _: bytes::Bytes) {}
    fn video(&self, _: EndpointId, _: Codec, p: Packet) {
        self.0.fetch_add(p.data.len() as u64, Relaxed);
        self.1.fetch_max(T0.get().unwrap().elapsed().as_millis() as u64 - p.pts_us / 1000, Relaxed);
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mbps: usize = std::env::args().nth(1).map_or(20, |s| s.parse().unwrap());
    T0.set(Instant::now()).ok();
    let who = |n: &str| Profile { name: n.into(), color: 0 };
    let (ka, kb) = (SecretKey::from_bytes(&rand::random()), SecretKey::from_bytes(&rand::random()));
    let (a, b) = if std::env::args().nth(2).is_some() { (Node::start(ka).await?, Node::start(kb).await?) } else { (Node::relay_only(ka).await?, Node::relay_only(kb).await?) };
    let (ra, _ea) = a.create("Medida", who("A"), Arc::new(Count::default()));
    tokio::time::sleep(Duration::from_secs(4)).await;
    let sink = Arc::new(Count::default());
    let (rb, _eb) = b.join(&ra.invite(), who("B"), sink.clone()).await?;
    ra.set_share(Some(nexus_core::proto::ShareInfo { width: 1920, height: 1080, fps: 30, codec: Codec::H264 }));
    tokio::time::sleep(Duration::from_secs(1)).await;
    rb.watch(a.id(), true);
    tokio::time::sleep(Duration::from_secs(3)).await;
    println!("parado: {:?} ms, assistindo: {}", ra.link(b.id()), ra.viewers());
    let mut rate = nexus_core::capture::Rate::new(mbps as u64 * 1_000_000);
    let mut now = if ra.relayed() { rate.start_low() } else { mbps as u64 * 1_000_000 };
    for s in 0..20 {
        for i in 0..30 {
            let key = (s == 0 && i == 0) || ra.needs_key();
            let data = vec![0u8; now as usize / 8 / 30].into();
            ra.send_video(Packet { data, key, pts_us: T0.get().unwrap().elapsed().as_micros() as u64 });
            tokio::time::sleep(Duration::from_millis(33)).await;
        }
        let d = ra.congestion();
        if let Some(n) = rate.tick(d) {
            now = n;
        }
        println!("{s:2}s rtt {:5} ms | atraso do vídeo {:5} ms | chegou {:5.1} Mbps | engasgou {d:?} | alvo {:.1} Mbps", ra.link(b.id()).map_or(0, |l| l.0), sink.1.swap(0, Relaxed), sink.0.swap(0, Relaxed) as f64 * 8e-6, now as f64 / 1e6);
    }
    Ok(())
}
