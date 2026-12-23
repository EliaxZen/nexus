//! Quanto custa mostrar 4K por software neste computador.
use nexus_core::video::{Codec, Decoder, Encoder, Next};
use std::time::Instant;
fn main() {
    nexus_core::video::quiet_logs();
    let mut e = Encoder::open("testsrc2=size=3840x2160:rate=60,format=yuv420p", "libx264", "preset=ultrafast:tune=zerolatency", 40_000_000, 60).unwrap();
    let mut ps = vec![];
    while ps.len() < 60 {
        if let Next::Packet(p) = e.next(false) { ps.push(p) }
    }
    let mut d = Decoder::open(Codec::H264).unwrap();
    let mut buf = Some(vec![0u8; 3840 * 2160 * 4]);
    for max in [(3840, 2160), (1920, 1080)] {
        let t = Instant::now();
        let mut n = 0;
        for p in &ps {
            if let Some(pic) = d.decode(&p.data, max, |w, h| { let mut b = buf.take().unwrap(); b.resize((w * h * 4) as usize, 0); b }).unwrap() { buf = Some(pic.pixels); n += 1 }
        }
        println!("{max:?}: {n} quadros, {:.1} ms por quadro", t.elapsed().as_secs_f64() * 1000.0 / n as f64);
    }
}
