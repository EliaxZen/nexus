//! Três aparelhos de verdade conversando pela rede local, com vídeo codificado e decodificado.
use iroh::{EndpointId, SecretKey};
use nexus_core::capture::{Area, Sharing, sources};
use nexus_core::proto::Profile;
use nexus_core::room::{Audio, Event, Node, Sink, Sound};
use nexus_core::share::{Quality, Resolution};
use nexus_core::video::{Codec, Decoder, Packet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::timeout;

#[derive(Default)]
struct Got {
    audio: Mutex<Vec<Sound>>,
    video: Mutex<Vec<(Codec, Packet)>>,
}
impl Sink for Got {
    fn audio(&self, _: EndpointId, s: Sound) {
        self.audio.lock().unwrap().push(s);
    }
    fn video(&self, _: EndpointId, c: Codec, p: Packet) {
        self.video.lock().unwrap().push((c, p));
    }
}
fn who(n: &str) -> Profile {
    Profile { name: n.into(), color: 1 }
}
async fn node(i: u8) -> Node {
    Node::local(SecretKey::from_bytes(&[i; 32])).await.unwrap()
}
async fn until(rx: &mut UnboundedReceiver<Event>, mut f: impl FnMut(&Event) -> bool) -> Event {
    timeout(Duration::from_secs(20), async {
        loop {
            let e = rx.recv().await.expect("sala fechou");
            if f(&e) {
                return e;
            }
        }
    })
    .await
    .expect("evento não chegou")
}

#[tokio::test(flavor = "multi_thread")]
async fn voz_tela_e_saida() {
    let (a, b) = (node(1).await, node(2).await);
    let (ga, gb) = (Arc::new(Got::default()), Arc::new(Got::default()));
    let (ra, mut ea) = a.create("Sessão de estudos", who("Ana"), ga.clone());
    let (rb, mut eb) = b.join_at(&ra.invite(), vec![a.addr()], who("Bia\n"), gb.clone()).await.unwrap();
    assert_eq!(rb.name(), "Sessão de estudos");
    let Event::Joined { profile, .. } = until(&mut ea, |e| matches!(e, Event::Joined { .. })).await else { unreachable!() };
    assert_eq!(profile.name, "Bia");

    ra.set_audio(true, false);
    until(&mut eb, |e| matches!(e, Event::State { state, .. } if state.muted)).await;
    // 0x78: cabeçalho de um quadro Opus de 20 ms.
    for i in 0..20 {
        if i == 10 {
            ra.heard(b.id(), 20);
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        rb.send_audio(Audio::Voice, i * 960, &[0x78, i as u8, 0, 0]);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // Transmissão real de ponta a ponta.
    let q = Quality { resolution: Resolution::P720, fps: 30, ..Default::default() };
    let r2 = ra.clone();
    let share = tokio::task::spawn_blocking(move || Sharing::start(env!("CARGO_BIN_EXE_transmissor-de-teste").as_ref(), r2, sources().remove(0), Area::Full, q, |_| ())).await.unwrap().unwrap();
    until(&mut eb, |e| matches!(e, Event::State { state, .. } if state.share.is_some())).await;
    assert_eq!(ra.viewers(), 0);
    rb.watch(a.id(), true);
    timeout(Duration::from_secs(20), async {
        while gb.video.lock().unwrap().len() < 45 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("vídeo não chegou");
    let v = gb.video.lock().unwrap().clone();
    assert!(v[0].1.key, "o primeiro quadro precisa ser completo");
    let mut dec = Decoder::open(v[0].0).unwrap();
    let mut seen = 0;
    for (_, p) in &v {
        if let Some(pic) = dec.decode(&p.data, (4096, 4096), |w, h| vec![0u8; (w * h * 4) as usize]).unwrap() {
            assert_eq!((pic.width, pic.height), (1280, 720));
            assert!(pic.pixels.iter().step_by(97).any(|p| *p > 200) && pic.pixels.iter().step_by(97).any(|p| *p < 60));
            seen += 1;
        }
    }
    assert!(seen >= 40, "só {seen} quadros decodificados");

    let heard = ga.audio.lock().unwrap().clone();
    let (copies, main): (Vec<_>, Vec<_>) = heard.iter().partition(|s| s.copy);
    assert!(main.len() >= 15);
    assert!(main.iter().all(|s| s.at == Some(s.seq * 960)));
    // Avisado da perda, o outro lado passou a repetir os dois quadros anteriores.
    assert!(copies.len() >= 10 && copies.iter().all(|s| s.seq >= 8 && s.at == Some(s.seq * 960)), "{copies:?}");
    drop(share);
    ra.set_share(None);
    until(&mut eb, |e| matches!(e, Event::State { state, .. } if state.share.is_none())).await;
    ra.leave();
    until(&mut eb, |e| matches!(e, Event::Left { .. })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn terceiro_encontra_todos_e_sala_sobrevive_sem_o_criador() {
    let (a, b, c) = (node(11).await, node(12).await, node(13).await);
    let s = || Arc::new(Got::default());
    let (ra, _ea) = a.create("", who("A"), s());
    let (rb, mut eb) = b.join_at(&ra.invite(), vec![a.addr()], who("B"), s()).await.unwrap();
    assert_eq!(ra.invite().hosts.len(), 2);
    ra.leave();
    until(&mut eb, |e| matches!(e, Event::Left { .. })).await;
    let (rc, _ec) = c.join_at(&ra.invite(), vec![b.addr()], who("C"), s()).await.unwrap();
    assert_eq!(rc.name(), "Nova sala");
    until(&mut eb, |e| matches!(e, Event::Joined { profile, .. } if profile.name == "C")).await;
    assert_eq!(rb.peers().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn segredo_errado_nao_entra() {
    let (a, b) = (node(21).await, node(22).await);
    let (ra, _e) = a.create("x", who("A"), Arc::new(Got::default()));
    let mut i = ra.invite();
    i.room[0] ^= 1;
    let e = b.join_at(&i, vec![a.addr()], who("B"), Arc::new(Got::default())).await.err().unwrap();
    assert!(e.to_string().contains("não está mais na sala"), "{e}");
    assert!(ra.peers().is_empty());
}
