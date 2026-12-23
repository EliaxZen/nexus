//! Captura e codifica a tela num processo à parte. Um driver ruim, o FFmpeg ou um antivírus pode derrubar esse
//! processo; a chamada continua, e a transmissão tenta o codificador seguinte.
//!
//! O app chama a si mesmo com [`ARG`]. Pela entrada vai uma linha com as tentativas (JSON) e depois ordens de uma
//! linha: `k` quadro completo, `b N` taxa de bits, `v 0|1` há alguém assistindo. Entrada fechada = pare.
//! Pela saída voltam mensagens `[tipo][tamanho u32][conteúdo]`; pelo canal de erros, texto para o registro.
use crate::capture::Rate;
use crate::diag;
use crate::proto::{MAX_FRAME, ShareInfo};
use crate::video::{Codec, Encoder, Next, Packet};
use anyhow::{Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// Primeiro argumento que transforma o app no processo de transmissão.
pub const ARG: &str = "--transmissor";

/// Um jeito de transmitir: de onde vem a imagem e quem codifica.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attempt {
    pub filter: String,
    pub encoder: String,
    pub opts: String,
    pub codec: Codec,
    pub bitrate: u64,
    pub fps: u32,
    /// O próprio laço marca o ritmo (imagem de teste).
    pub pace: bool,
}

const TRY: u8 = b'T';
const REFUSED: u8 = b'R';
const OPEN: u8 = b'O';
const PACKET: u8 = b'P';
const ALIVE: u8 = b'A';
const END: u8 = b'E';

// ---- dentro do processo separado ----

fn put(tag: u8, parts: &[&[u8]]) -> std::io::Result<()> {
    let n: usize = parts.iter().map(|p| p.len()).sum();
    let mut o = std::io::stdout().lock();
    o.write_all(&[tag])?;
    o.write_all(&(n as u32).to_le_bytes())?;
    parts.iter().try_for_each(|p| o.write_all(p))?;
    o.flush()
}

#[derive(Default)]
struct Orders {
    stop: AtomicBool,
    key: AtomicBool,
    viewers: AtomicBool,
    /// 0 = nada mudou.
    bitrate: AtomicU64,
}

/// O processo de transmissão inteiro. Só volta quando não há mais o que fazer.
pub fn child() {
    // Os drivers rodam dentro desta thread; a pilha padrão é curta para alguns.
    std::thread::Builder::new().name("nexus-share".into()).stack_size(8 << 20).spawn(work).map(|t| t.join()).ok();
}
fn work() {
    diag::start_child();
    crate::video::quiet_logs();
    stay_awake();
    let mut lines = BufReader::new(std::io::stdin()).lines();
    let Some(Ok(first)) = lines.next() else { return };
    let Ok(tries) = serde_json::from_str::<Vec<Attempt>>(&first) else { return };
    let orders = Arc::new(Orders::default());
    let o = orders.clone();
    std::thread::spawn(move || {
        for l in lines.map_while(Result::ok) {
            match l.split_once(' ').unwrap_or((&l, "")) {
                ("k", _) => o.key.store(true, Relaxed),
                ("b", n) => o.bitrate.store(n.parse().unwrap_or(0), Relaxed),
                ("v", n) => o.viewers.store(n == "1", Relaxed),
                _ => {}
            }
        }
        // O app mandou parar ou morreu. Se o driver travar ao fechar, este processo não pode ficar para trás.
        o.stop.store(true, Relaxed);
        std::thread::sleep(Duration::from_millis(1500));
        die();
    });
    let crash = std::env::var("NEXUS_QUEDA").unwrap_or_default();
    for (i, t) in tries.iter().enumerate() {
        if put(TRY, &[&(i as u32).to_le_bytes()]).is_err() {
            return;
        }
        if crash == format!("abrir:{}", t.encoder) {
            diag::segfault();
        }
        match Encoder::open(&t.filter, &t.encoder, &t.opts, t.bitrate, t.fps) {
            Err(e) => {
                if put(REFUSED, &[format!("{e:#}").as_bytes()]).is_err() {
                    return;
                }
            }
            Ok(enc) => {
                if put(OPEN, &[&enc.width.to_le_bytes(), &enc.height.to_le_bytes()]).is_ok() {
                    pump(enc, t, &orders, crash == format!("quadro:{}", t.encoder));
                }
                return;
            }
        }
    }
}

fn pump(mut enc: Encoder, t: &Attempt, o: &Orders, crash: bool) {
    let start = Instant::now();
    let (mut n, mut sent, mut alive) = (0u64, 0u32, Instant::now());
    while !o.stop.load(Relaxed) {
        if alive.elapsed() >= Duration::from_secs(1) {
            alive = Instant::now();
            if put(ALIVE, &[]).is_err() {
                return;
            }
        }
        if !o.viewers.load(Relaxed) {
            // Ninguém assistindo: não gasta placa de vídeo.
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        match o.bitrate.swap(0, Relaxed) {
            0 => {}
            b => enc.set_bitrate(b),
        }
        let key = o.key.load(Relaxed);
        match enc.next(key) {
            Next::Packet(p) => {
                o.key.fetch_and(!key, Relaxed);
                if put(PACKET, &[&[p.key as u8], &p.pts_us.to_le_bytes(), &p.data]).is_err() {
                    return;
                }
                sent += 1;
                if crash && sent == 10 {
                    diag::segfault();
                }
            }
            Next::Pending => drop(o.key.fetch_and(!key, Relaxed)),
            Next::Idle => std::thread::sleep(Duration::from_millis(1)),
            Next::End(code) => return drop(put(END, &[&code.to_le_bytes()])),
        }
        if t.pace {
            n += 1;
            std::thread::sleep(Duration::from_micros(n * 1_000_000 / t.fps as u64).saturating_sub(start.elapsed()));
        }
    }
}

/// Sai na hora, sem dar aos drivers a chance de travar na despedida.
fn die() -> ! {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        _ = TerminateProcess(GetCurrentProcess(), 0);
    }
    #[cfg(not(windows))]
    unsafe {
        libc::_exit(0)
    }
    #[allow(unreachable_code)]
    std::process::abort()
}

/// Sem janela própria, o Windows 11 poderia tratar este processo como tarefa de fundo e deixá-lo lento.
fn stay_awake() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::*;
        let s = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED, StateMask: 0 };
        _ = SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&raw const s).cast(), size_of_val(&s) as u32);
    }
}

// ---- dentro do app ----

/// Para onde vai o vídeo: a sala, ou o teste da tela de diagnóstico.
pub trait Out: Send + Sync + 'static {
    fn viewers(&self) -> usize;
    fn needs_key(&self) -> bool;
    fn relayed(&self) -> bool;
    fn congestion(&self) -> Option<u64>;
    fn send(&self, p: Packet);
    fn set_share(&self, i: Option<ShareInfo>);
}

/// O que acontece depois que a transmissão já começou.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// O codificador caiu e outro assumiu.
    Recovered,
    /// A janela foi fechada ou a captura parou.
    Ended,
    /// Nenhum outro jeito funcionou.
    Failed,
    /// Alguém de fora encerrou o processo.
    Killed,
}

/// Por que o processo separado acabou.
#[derive(Debug, PartialEq)]
enum Fate {
    Stopped,
    Ended,
    /// Nenhuma tentativa abriu.
    Refused(String),
    /// Morreu ou travou sozinho na tentativa de número tal.
    Crashed(usize),
    Killed,
}

pub const KILLED: &str = "Outro programa encerrou a transmissão, talvez o antivírus. A conversa continua. Veja o Histórico de proteção do Windows.";
const BLOCKED: &str = "O antivírus do Windows bloqueou o NEXUS. A conversa continua. Veja o Histórico de proteção do Windows.";
const NONE: &str = "Não consegui transmitir. A conversa continua. Atualize o driver da placa de vídeo ou tente uma resolução menor.";

/// Travado em alguma chamada do driver por mais que isto = caiu.
const PATIENCE: Duration = Duration::from_secs(12);

pub struct Running {
    pub info: ShareInfo,
    pub encoder: String,
}

/// Transmite até `stop`. Volta quando a primeira tentativa der certo ou todas falharem; o resto segue numa thread.
pub fn start(program: PathBuf, tries: Vec<Attempt>, out: Arc<dyn Out>, adapt: bool, stop: Arc<AtomicBool>, notice: impl Fn(Notice) + Send + 'static) -> Result<Running> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().name("nexus-share".into()).spawn(move || {
        let mut ready = Some(tx);
        let mut tries = &tries[..];
        let mut shown = None;
        loop {
            let live = |i: usize, info: ShareInfo, name: &str| {
                // Repetir o mesmo anúncio desligaria quem já está assistindo.
                if shown.replace(info) != Some(info) {
                    out.set_share(Some(info));
                }
                match ready.take() {
                    Some(tx) => drop(tx.send(Ok(Running { info, encoder: name.to_owned() }))),
                    None => notice(Notice::Recovered),
                }
                tracing::info!("transmitindo {}x{} a {} FPS com {name} (tentativa {})", info.width, info.height, info.fps, i + 1);
            };
            let fate = run(&program, tries, &*out, adapt, &stop, live);
            tracing::info!("transmissão: {fate:?}");
            let (error, note) = match fate {
                Ok(Fate::Crashed(i)) if i + 1 < tries.len() && !stop.load(Relaxed) => {
                    tries = &tries[i + 1..];
                    continue;
                }
                Ok(Fate::Stopped) => return,
                Ok(Fate::Ended) => (anyhow!(NONE), Notice::Ended),
                Ok(Fate::Killed) => (anyhow!(KILLED), Notice::Killed),
                Ok(Fate::Refused(_) | Fate::Crashed(_)) => (anyhow!(NONE), Notice::Failed),
                Err(e) => (e, Notice::Failed),
            };
            if let Some(tx) = ready.take() {
                tx.send(Err(error)).ok();
            } else if !stop.swap(true, Relaxed) {
                out.set_share(None);
                notice(note);
            }
            return;
        }
    })?;
    rx.recv().unwrap_or_else(|_| bail!(NONE))
}

enum Heard {
    Try(usize),
    Open(u32, u32),
    Refused(String),
    Key,
    Alive,
    End(i32),
}

fn listen(mut r: impl Read, out: &dyn Out, tx: &mpsc::Sender<Heard>) -> Result<()> {
    let four = |b: &[u8], i: usize| b.get(i..i + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or(anyhow!("mensagem curta"));
    loop {
        let mut h = [0; 5];
        r.read_exact(&mut h)?;
        let n = u32::from_le_bytes(h[1..].try_into()?) as usize;
        ensure!(n <= MAX_FRAME, "mensagem grande demais");
        let mut b = vec![0; n];
        r.read_exact(&mut b)?;
        tx.send(match h[0] {
            PACKET => {
                ensure!(n > 9, "quadro vazio");
                let key = b[0] == 1;
                let pts_us = u64::from_le_bytes(b[1..9].try_into()?);
                out.send(Packet { data: bytes::Bytes::from(b).slice(9..), key, pts_us });
                if key { Heard::Key } else { Heard::Alive }
            }
            ALIVE => Heard::Alive,
            TRY => Heard::Try(four(&b, 0)? as usize),
            OPEN => Heard::Open(four(&b, 0)?, four(&b, 4)?),
            REFUSED => Heard::Refused(String::from_utf8_lossy(&b).into_owned()),
            END => Heard::End(four(&b, 0)? as i32),
            _ => bail!("mensagem desconhecida"),
        })?;
    }
}

fn run(program: &Path, tries: &[Attempt], out: &dyn Out, adapt: bool, stop: &AtomicBool, mut live: impl FnMut(usize, ShareInfo, &str)) -> Result<Fate> {
    let mut c = Command::new(program).arg(ARG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| {
        tracing::error!("não abri o processo de transmissão: {e}");
        // ERROR_VIRUS_INFECTED e ERROR_VIRUS_DELETED.
        if cfg!(windows) && matches!(e.raw_os_error(), Some(225 | 226)) { anyhow!(BLOCKED) } else { anyhow!("Não consegui abrir a transmissão ({e}). A conversa continua.") }
    })?;
    let mut to = c.stdin.take().unwrap();
    let (from, err) = (c.stdout.take().unwrap(), c.stderr.take().unwrap());
    let first = serde_json::to_string(tries)?;
    std::thread::scope(|s| {
        let notes = s.spawn(move || {
            let mut fell = false;
            for l in BufReader::new(err).split(b'\n').map_while(Result::ok) {
                let l = String::from_utf8_lossy(&l);
                fell |= l.starts_with(diag::FELL);
                tracing::warn!("transmissor: {}", l.trim_end());
            }
            fell
        });
        let (tx, rx) = mpsc::channel();
        s.spawn(move || {
            if let Err(e) = listen(from, out, &tx) {
                tracing::debug!("transmissor: {e:#}");
            }
        });
        writeln!(to, "{first}").ok();
        let (fate, at) = drive(&rx, &mut to, tries, out, adapt, stop, &mut live);
        drop(to);
        let (status, patient) = finish(&mut c, if fate == Some(Fate::Crashed(at)) { Duration::ZERO } else { Duration::from_secs(3) });
        let fell = notes.join().unwrap_or(false);
        Ok(match fate {
            Some(f) => f,
            None => {
                tracing::warn!("o processo de transmissão acabou sozinho: {status:?}");
                if fell || !patient || status.is_some_and(|s| crashed(&s)) { Fate::Crashed(at) } else { Fate::Killed }
            }
        })
    })
}

/// Conversa com o processo separado até ele acabar (`None` = morreu sem avisar) ou não ser mais preciso.
fn drive(rx: &mpsc::Receiver<Heard>, to: &mut ChildStdin, tries: &[Attempt], out: &dyn Out, adapt: bool, stop: &AtomicBool, live: &mut impl FnMut(usize, ShareInfo, &str)) -> (Option<Fate>, usize) {
    let (mut at, mut why) = (0, String::new());
    let mut open: Option<Rate> = None;
    let mut risky = None;
    let mut heard = Instant::now();
    let (mut watched, mut relayed, mut asked) = (false, false, None::<Instant>);
    let mut tick = Instant::now();
    while !stop.load(Relaxed) {
        match rx.recv_timeout(Duration::from_millis(5)) {
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                // Acabou a lista sem ninguém abrir.
                let refused = open.is_none() && at + 1 == tries.len() && !why.is_empty();
                return (refused.then_some(Fate::Refused(why)), at);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(h) => {
                heard = Instant::now();
                match h {
                    Heard::Try(i) => {
                        let Some(t) = tries.get(i) else { return (Some(Fate::Refused("tentativa desconhecida".into())), at) };
                        (at, why) = (i, String::new());
                        risky = Some(diag::risky(&format!("transmitir: abrindo {}", t.encoder)));
                    }
                    Heard::Refused(e) => {
                        tracing::info!("{} indisponível: {e}", tries[at].encoder);
                        why = e;
                    }
                    Heard::Open(width, height) => {
                        let t = &tries[at];
                        open = Some(Rate::new(t.bitrate));
                        risky = Some(diag::risky("transmitir: primeiro quadro"));
                        live(at, ShareInfo { width, height, fps: t.fps, codec: t.codec }, &t.encoder);
                    }
                    Heard::Key => (asked, risky) = (None, None),
                    Heard::Alive => {}
                    Heard::End(code) => {
                        tracing::info!("a captura acabou ({code})");
                        return (Some(Fate::Ended), at);
                    }
                }
            }
        }
        if heard.elapsed() > PATIENCE {
            tracing::warn!("{} travou", tries[at].encoder);
            return (Some(Fate::Crashed(at)), at);
        }
        let Some(rate) = &mut open else { continue };
        // Se a escrita falhar, o processo morreu, e a leitura logo conta isso.
        let on = out.viewers() > 0;
        if on != watched {
            watched = on;
            writeln!(to, "v {}", on as u8).ok();
        }
        if !on {
            continue;
        }
        if adapt && !relayed && out.relayed() {
            relayed = true;
            writeln!(to, "b {}", rate.start_low()).ok();
        }
        if out.needs_key() && asked.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
            asked = Some(Instant::now());
            writeln!(to, "k").ok();
        }
        if adapt && tick.elapsed() >= Duration::from_secs(1) {
            tick = Instant::now();
            if let Some(b) = rate.tick(out.congestion()) {
                tracing::info!("taxa de bits agora: {:.1} Mbps", b as f64 / 1e6);
                writeln!(to, "b {b}").ok();
            }
        }
    }
    drop(risky);
    (Some(Fate::Stopped), at)
}

/// Espera o processo sair; passou do tempo, encerra. Devolve se ele saiu por conta própria.
fn finish(c: &mut Child, wait: Duration) -> (Option<ExitStatus>, bool) {
    let end = Instant::now() + wait;
    loop {
        match c.try_wait() {
            Ok(Some(s)) => return (Some(s), true),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                c.kill().ok();
                return (c.wait().ok(), false);
            }
        }
    }
}

/// Falha do próprio processo, e não alguém de fora que o encerrou.
fn crashed(s: &ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        s.signal().is_some_and(|n| n != libc::SIGKILL && n != libc::SIGTERM)
    }
    #[cfg(not(unix))]
    {
        // Exceções têm códigos 0xC…; 3 é o `abort()` do C.
        s.code().is_some_and(|c| c as u32 >= 0x8000_0000 || c == 3)
    }
}

// ---- teste sem ninguém na sala ----

#[derive(Default)]
struct Probe {
    got: std::sync::Mutex<Vec<Packet>>,
}
impl Out for Probe {
    fn viewers(&self) -> usize {
        1
    }
    fn needs_key(&self) -> bool {
        // Um pedido no meio confere se o codificador obedece.
        let g = self.got.lock().unwrap();
        g.is_empty() || (g.len() > 5 && g[5..].iter().all(|p| !p.key))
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
    fn set_share(&self, _: Option<ShareInfo>) {}
}

/// Experimenta cada tentativa sozinha por `time` e conta o que houve com ela, uma linha para cada.
pub fn check(program: &Path, tries: &[Attempt], time: Duration) -> Vec<(String, bool)> {
    tries
        .iter()
        .map(|t| {
            let out = Arc::new(Probe::default());
            let stop = Arc::new(AtomicBool::new(false));
            let (o, s) = (out.clone(), stop.clone());
            let clock = std::thread::spawn(move || {
                let start = Instant::now();
                while !s.load(Relaxed) && (start.elapsed() < time || (o.got.lock().unwrap().is_empty() && start.elapsed() < PATIENCE)) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                s.store(true, Relaxed);
            });
            let mut size = None;
            let begin = Instant::now();
            let fate = run(program, std::slice::from_ref(t), &*out, false, &stop, |_, i, _| size = Some((i, begin.elapsed())));
            stop.store(true, Relaxed);
            clock.join().ok();
            let got = out.got.lock().unwrap();
            let result = match (&fate, size) {
                (Ok(Fate::Stopped), Some((i, d))) => match decoded(t.codec, &got) {
                    Ok(n) if n > 0 => return (format!("{}: funciona, {}×{}, abriu em {} ms, {} quadros, {n} conferidos", t.encoder, i.width, i.height, d.as_millis(), got.len()), true),
                    Ok(_) => "abriu, mas nenhuma imagem chegou".into(),
                    Err(e) => format!("abriu, mas a imagem veio com defeito: {e:#}"),
                },
                (Ok(Fate::Refused(e)), _) => format!("indisponível ({e})"),
                (Ok(Fate::Crashed(_)), Some(_)) => "CAIU depois de abrir".into(),
                (Ok(Fate::Crashed(_)), None) => "CAIU ao abrir".into(),
                (Ok(Fate::Killed), _) => "encerrado por outro programa".into(),
                (Ok(f), _) => format!("{f:?}"),
                (Err(e), _) => format!("{e:#}"),
            };
            (format!("{}: {result}", t.encoder), false)
        })
        .collect()
}

fn decoded(codec: Codec, got: &[Packet]) -> Result<usize> {
    let mut d = crate::video::Decoder::open(codec)?;
    let mut n = 0;
    for p in got.iter().take(30) {
        n += d.decode(&p.data, (640, 640), |w, h| vec![0u8; (w * h * 4) as usize])?.is_some() as usize;
    }
    Ok(n)
}
