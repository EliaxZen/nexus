//! O processo de transmissão cai, trava ou é encerrado; o app segue em pé e sabe o que houve.
#![cfg(unix)]
use nexus_core::proto::ShareInfo;
use nexus_core::sender::{self, Attempt, Notice, Out};
use nexus_core::video::{Codec, Packet};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Tv {
    got: Mutex<Vec<Packet>>,
    shares: Mutex<Vec<Option<ShareInfo>>>,
}
impl Out for Tv {
    fn viewers(&self) -> usize {
        1
    }
    fn needs_key(&self) -> bool {
        self.got.lock().unwrap().is_empty()
    }
    fn relayed(&self) -> bool {
        false
    }
    fn congestion(&self) -> Option<u64> {
        None
    }
    fn send(&self, p: Packet) {
        self.got.lock().unwrap().push(p);
    }
    fn set_share(&self, i: Option<ShareInfo>) {
        self.shares.lock().unwrap().push(i);
    }
}
fn attempt(encoder: &str, height: u32) -> Attempt {
    Attempt {
        filter: format!("testsrc2=size=320x{height}:rate=60,format=yuv420p"),
        encoder: encoder.into(),
        opts: "preset=ultrafast:tune=zerolatency:forced-idr=1".into(),
        codec: Codec::H264,
        bitrate: 1_000_000,
        fps: 60,
        pace: true,
    }
}
fn until(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
struct Program(std::path::PathBuf);
impl Drop for Program {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}
struct Case {
    /// Precisa existir enquanto houver outra tentativa por fazer.
    _program: Program,
    tv: Arc<Tv>,
    stop: Arc<AtomicBool>,
    notices: mpsc::Receiver<Notice>,
    started: anyhow::Result<sender::Running>,
}
/// Os testes rodam juntos no mesmo processo: a queda é pedida por um programa intermediário, e não pelo ambiente daqui.
fn go(env: &str, tries: Vec<Attempt>) -> Case {
    let p = std::env::temp_dir().join(format!("nexus-transmissor-{}", rand::random::<u64>()));
    let text = format!("#!/bin/sh\n{env}\nexec '{}' \"$@\"\n", env!("CARGO_BIN_EXE_transmissor-de-teste"));
    // Quem escreve é outro processo: aberto aqui, o arquivo vazaria para o que outro teste estivesse iniciando ("Text file busy").
    assert!(std::process::Command::new("sh").args(["-c", "printf %s \"$1\" > \"$0\" && chmod 755 \"$0\""]).arg(&p).arg(text).status().unwrap().success());
    let (tv, stop, (tx, notices)) = (Arc::new(Tv::default()), Arc::new(AtomicBool::new(false)), mpsc::channel());
    let started = sender::start(p.clone(), tries, tv.clone(), true, stop.clone(), move |n| _ = tx.send(n));
    Case { _program: Program(p), tv, stop, notices, started }
}

#[test]
fn queda_ao_abrir_passa_para_o_proximo() {
    let c = go("export NEXUS_QUEDA=abrir:h264_ruim", vec![attempt("h264_ruim", 240), attempt("libx264", 240)]);
    assert_eq!(c.started.unwrap().encoder, "libx264");
    until("sem imagem", || c.tv.got.lock().unwrap().len() > 20);
    assert!(c.tv.got.lock().unwrap()[0].key);
    c.stop.store(true, Relaxed);
    assert!(c.notices.recv().is_err(), "parar de propósito não é aviso");
}

#[test]
fn codificador_ausente_passa_para_o_proximo_no_mesmo_processo() {
    let c = go("", vec![attempt("h264_ruim", 240), attempt("libx264", 240)]);
    assert_eq!(c.started.unwrap().encoder, "libx264");
    c.stop.store(true, Relaxed);
}

#[test]
fn queda_no_meio_troca_e_avisa_ou_desiste_sem_derrubar_ninguem() {
    // Cai depois de três quadros nas duas tentativas.
    let c = go("export NEXUS_QUEDA=quadro:libx264", vec![attempt("libx264", 240), attempt("libx264", 200)]);
    c.started.unwrap();
    let wait = |n| assert_eq!(c.notices.recv_timeout(Duration::from_secs(10)), Ok(n));
    wait(Notice::Recovered);
    wait(Notice::Failed);
    let s: Vec<_> = c.tv.shares.lock().unwrap().iter().map(|s| s.map(|i| i.height)).collect();
    assert_eq!(s, [Some(240), Some(200), None]);
    assert!(c.stop.load(Relaxed));
}

#[test]
fn encerrado_por_fora_nao_insiste() {
    let c = go("(sleep 1; kill -9 $$) &", vec![attempt("libx264", 240), attempt("libx264", 200)]);
    c.started.unwrap();
    assert_eq!(c.notices.recv_timeout(Duration::from_secs(10)), Ok(Notice::Killed));
    assert_eq!(c.tv.shares.lock().unwrap().len(), 2);
}

#[test]
fn travado_ou_ausente_vira_erro_claro() {
    let c = go("exec sleep 60", vec![attempt("libx264", 240)]);
    let e = c.started.err().unwrap().to_string();
    assert!(e.contains("A conversa continua"), "{e}");
    let e = sender::start("/nada/aqui".into(), vec![attempt("libx264", 240)], Arc::new(Tv::default()), true, Default::default(), |_| ()).err().unwrap().to_string();
    assert!(e.contains("A conversa continua"), "{e}");
}

#[test]
fn teste_sem_sala_conta_o_que_houve_com_cada_um() {
    let r = sender::check(env!("CARGO_BIN_EXE_transmissor-de-teste").as_ref(), &[attempt("h264_ruim", 240), attempt("libx264", 240)], Duration::from_secs(1));
    assert!(!r[0].1 && r[0].0.contains("indisponível"), "{r:?}");
    assert!(r[1].1 && r[1].0.contains("320×240"), "{r:?}");
}
