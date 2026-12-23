//! Sala em malha: cada pessoa se conecta direto a todas as outras, com criptografia de ponta a ponta.
use crate::invite::Invite;
use crate::proto::{self, ALPN, Hello, MAX_FRAME, Msg, Profile, ShareInfo, State, Welcome};
use crate::video::{Codec, Packet};
use anyhow::{Result, anyhow, bail, ensure};
use bytes::{Bytes, BytesMut};
use iroh::tls::CaTlsConfig;
use rustls_pki_types::{CertificateDer, pem::PemObject};
use iroh::endpoint::{Connection, QuicTransportConfig, VarInt, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, mpsc};

/// Malha direta: acima disso o upload de quem transmite não dá conta.
pub const MAX_PEERS: usize = 9;

#[derive(Debug)]
pub enum Event {
    Joined { id: EndpointId, profile: Profile },
    Left { id: EndpointId },
    State { id: EndpointId, state: State },
    /// Caiu e está tentando voltar.
    Reconnecting { id: EndpointId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Audio {
    Voice = 0,
    System = 1,
}

/// Quem recebe a mídia que chega. Chamado de tarefas de rede: precisa ser rápido.
pub trait Sink: Send + Sync + 'static {
    fn audio(&self, from: EndpointId, kind: Audio, seq: u32, opus: Bytes);
    fn video(&self, from: EndpointId, codec: Codec, packet: Packet);
}

struct Viewer {
    tx: mpsc::Sender<Packet>,
    wait_key: bool,
    dropped: u32,
    flow: Arc<Flow>,
}

/// O que já foi enviado a um espectador e ainda não chegou.
/// Sem isto, uma rede lenta guarda segundos de vídeo na fila e atrasa a voz junto.
#[derive(Default)]
struct Flow {
    /// Número do fluxo QUIC, para não contar confirmação de uma transmissão anterior.
    stream: AtomicU64,
    going: Mutex<VecDeque<(Instant, usize)>>,
    arrived: AtomicU64,
    moved: Notify,
}
/// Um quadro pode estar atrasado até a ida e volta normal da rede mais isto.
const LATE: Duration = Duration::from_millis(150);

impl Flow {
    fn got(&self) {
        if let Some((_, n)) = self.going.lock().unwrap().pop_front() {
            self.arrived.fetch_add(n as u64, Relaxed);
        }
        self.moved.notify_one();
    }
    /// Espera até os quadros anteriores estarem chegando em dia.
    async fn clear(&self, normal: Duration, gone: impl Fn() -> bool) {
        while self.going.lock().unwrap().front().is_some_and(|(t, _)| t.elapsed() > normal + LATE) {
            if gone() {
                return;
            }
            tokio::time::timeout(LATE, self.moved.notified()).await.ok();
        }
    }
}

struct Peer {
    conn: Connection,
    ctl: mpsc::UnboundedSender<Msg>,
    profile: Profile,
    viewer: Option<Viewer>,
}

struct Inner {
    ep: Endpoint,
    secret: [u8; 16],
    profile: Profile,
    name: Mutex<String>,
    peers: Mutex<HashMap<EndpointId, Peer>>,
    state: Mutex<State>,
    events: mpsc::UnboundedSender<Event>,
    sink: Arc<dyn Sink>,
    need_key: AtomicBool,
    seq: [AtomicU32; 2],
    closed: AtomicBool,
}

/// Uma por app: guarda a identidade e a conexão com a internet; as salas usam ela.
pub struct Node {
    ep: Endpoint,
    current: Arc<Mutex<Weak<Inner>>>,
}

impl Node {
    pub async fn start(key: SecretKey) -> Result<Self> {
        Self::with(Self::public(), key).await
    }
    /// Só pelo retransmissor, como numa rede que bloqueia conexão direta. Usado para medir.
    pub async fn relay_only(key: SecretKey) -> Result<Self> {
        Self::with(Self::public().clear_ip_transports(), key).await
    }
    fn public() -> iroh::endpoint::Builder {
        // Redes de empresa: respeita o proxy e o certificado que o sistema mandar usar.
        let mut b = Endpoint::builder(presets::N0).proxy_from_env();
        if let Some(f) = std::env::var_os("SSL_CERT_FILE") {
            let certs = CertificateDer::pem_file_iter(f).map(|i| i.flatten().collect::<Vec<_>>()).unwrap_or_default();
            b = b.ca_tls_config(CaTlsConfig::embedded().with_extra_roots(certs));
        }
        b
    }
    /// Só rede local, sem serviços externos. Usado nos testes.
    pub async fn local(key: SecretKey) -> Result<Self> {
        Self::with(Endpoint::builder(presets::Minimal), key).await
    }
    async fn with(b: iroh::endpoint::Builder, key: SecretKey) -> Result<Self> {
        let t = QuicTransportConfig::builder()
            .stream_receive_window(VarInt::from_u32(16 << 20))
            // Pouco vídeo parado na fila do sistema: rede lenta vira quadro pulado, não atraso.
            .send_window(4 << 20)
            .keep_alive_interval(Duration::from_secs(3))
            .max_idle_timeout(Some(Duration::from_secs(12).try_into()?))
            .build();
        let ep = b.secret_key(key).alpns(vec![ALPN.to_vec()]).transport_config(t).bind().await?;
        let current: Arc<Mutex<Weak<Inner>>> = Default::default();
        let (e, cur) = (ep.clone(), current.clone());
        tokio::spawn(async move {
            while let Some(inc) = e.accept().await {
                let room = cur.lock().unwrap().clone();
                tokio::spawn(async move {
                    if let Ok(a) = inc.accept()
                        && let Ok(conn) = a.await
                        && let Err(e) = welcome(conn, room).await
                    {
                        tracing::debug!("conexão recusada: {e:#}");
                    }
                });
            }
        });
        Ok(Self { ep, current })
    }
    pub fn id(&self) -> EndpointId {
        self.ep.id()
    }
    pub async fn close(&self) {
        self.ep.close().await;
    }
    pub fn addr(&self) -> EndpointAddr {
        self.ep.addr()
    }

    fn room(&self, secret: [u8; 16], name: String, profile: Profile, sink: Arc<dyn Sink>) -> (Room, mpsc::UnboundedReceiver<Event>) {
        let (events, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            ep: self.ep.clone(),
            secret,
            profile: profile.clean(),
            name: Mutex::new(name),
            peers: Default::default(),
            state: Default::default(),
            events,
            sink,
            need_key: AtomicBool::new(true),
            seq: Default::default(),
            closed: AtomicBool::new(false),
        });
        *self.current.lock().unwrap() = Arc::downgrade(&inner);
        (Room(inner), rx)
    }

    pub fn create(&self, name: &str, profile: Profile, sink: Arc<dyn Sink>) -> (Room, mpsc::UnboundedReceiver<Event>) {
        self.room(rand::random(), clean_room(name), profile, sink)
    }

    /// Reabre uma sala conhecida mesmo que não haja ninguém nela.
    pub fn reopen(&self, secret: [u8; 16], name: &str, profile: Profile, sink: Arc<dyn Sink>) -> (Room, mpsc::UnboundedReceiver<Event>) {
        self.room(secret, clean_room(name), profile, sink)
    }

    pub async fn join(&self, invite: &Invite, profile: Profile, sink: Arc<dyn Sink>) -> Result<(Room, mpsc::UnboundedReceiver<Event>)> {
        self.join_at(invite, invite.hosts.iter().map(|&h| h.into()).collect(), profile, sink).await
    }

    pub async fn join_at(&self, invite: &Invite, hosts: Vec<EndpointAddr>, profile: Profile, sink: Arc<dyn Sink>) -> Result<(Room, mpsc::UnboundedReceiver<Event>)> {
        let (room, rx) = self.room(invite.room, "Sala".into(), profile, sink);
        let mut last = anyhow!("A sala está vazia: quem convidou precisa estar com ela aberta.");
        for h in hosts.into_iter().filter(|h| h.id != self.id()) {
            match tokio::time::timeout(Duration::from_secs(15), dial(&room.0, h)).await {
                Ok(Ok(())) => return Ok((room, rx)),
                Ok(Err(e)) if e.downcast_ref::<Refused>().is_some() => last = e,
                Ok(Err(e)) => tracing::warn!("entrada falhou: {e:#}"),
                Err(_) => {}
            }
        }
        room.leave();
        Err(last)
    }
}

fn clean_room(n: &str) -> String {
    let n: String = n.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    if n.is_empty() { "Nova sala".into() } else { n }
}

#[derive(Debug)]
struct Refused(&'static str);
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Refused {}

/// Lado de quem recebe a conexão.
async fn welcome(conn: Connection, room: Weak<Inner>) -> Result<()> {
    let (mut tx, mut rx) = tokio::time::timeout(Duration::from_secs(10), conn.accept_bi()).await??;
    let hello: Hello = tokio::time::timeout(Duration::from_secs(10), proto::read(&mut rx)).await??;
    let id = conn.remote_id();
    let answer = match room.upgrade().filter(|r| r.secret == hello.room && !r.closed.load(Relaxed)) {
        None => Err(Welcome::NotHere),
        Some(r) => {
            let r = &r;
            let peers = r.peers.lock().unwrap();
            if peers.len() >= MAX_PEERS && !peers.contains_key(&id) {
                Err(Welcome::Full)
            } else {
                let ids = peers.keys().copied().filter(|p| *p != id).collect();
                drop(peers);
                let yes = Welcome::Ok { profile: r.profile.clone(), room_name: r.name.lock().unwrap().clone(), peers: ids };
                Ok((yes, r.clone()))
            }
        }
    };
    match answer {
        Err(no) => {
            proto::write(&mut tx, &no).await?;
            tx.finish()?;
            tokio::time::timeout(Duration::from_secs(3), conn.closed()).await.ok();
            Ok(())
        }
        Ok((yes, r)) => {
            proto::write(&mut tx, &yes).await?;
            attach(&r, conn, tx, rx, hello.profile.clean(), false);
            Ok(())
        }
    }
}

/// Lado de quem liga.
fn dial(r: &Arc<Inner>, addr: EndpointAddr) -> std::pin::Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
    Box::pin(async move {
        let conn = r.ep.connect(addr, ALPN).await?;
        let (mut tx, mut rx) = conn.open_bi().await?;
        proto::write(&mut tx, &Hello { room: r.secret, profile: r.profile.clone() }).await?;
        match proto::read(&mut rx).await? {
            Welcome::NotHere => bail!(Refused("Essa pessoa não está mais na sala. Peça um convite novo.")),
            Welcome::Full => bail!(Refused("A sala está cheia.")),
            Welcome::Ok { profile, room_name, peers } => {
                ensure!(!r.closed.load(Relaxed), "sala fechada");
                *r.name.lock().unwrap() = clean_room(&room_name);
                attach(r, conn, tx, rx, profile.clean(), true);
                meet(r, peers, true);
                Ok(())
            }
        }
    })
}

/// Liga para quem ainda não conhecemos. Quem chega liga para todos; entre dois que já estavam,
/// liga o de menor id, para não abrir duas conexões.
fn meet(r: &Arc<Inner>, ids: Vec<EndpointId>, newcomer: bool) {
    let me = r.ep.id();
    for id in ids.into_iter().take(MAX_PEERS) {
        if id == me || r.peers.lock().unwrap().contains_key(&id) || (!newcomer && me > id) {
            continue;
        }
        let r = r.clone();
        tokio::spawn(async move {
            if let Err(e) = dial(&r, id.into()).await {
                tracing::warn!("não conectei a {}: {e:#}", id.fmt_short());
            }
        });
    }
}

fn attach(r: &Arc<Inner>, conn: Connection, mut tx: iroh::endpoint::SendStream, mut rx: iroh::endpoint::RecvStream, profile: Profile, dialed: bool) {
    let id = conn.remote_id();
    let (ctl, mut ctl_rx) = mpsc::unbounded_channel::<Msg>();
    let others: Vec<_> = {
        let mut peers = r.peers.lock().unwrap();
        ctl.send(Msg::State(r.state.lock().unwrap().clone())).ok();
        if let Some(old) = peers.insert(id, Peer { conn: conn.clone(), ctl, profile: profile.clone(), viewer: None }) {
            old.conn.close(1u32.into(), b"trocada");
        }
        for p in peers.values() {
            p.ctl.send(Msg::Peers(peers.keys().copied().collect())).ok();
        }
        peers.keys().copied().collect()
    };
    tracing::info!("{} na sala ({} conectados)", id.fmt_short(), others.len());
    r.events.send(Event::Joined { id, profile }).ok();

    tokio::spawn(async move {
        while let Some(m) = ctl_rx.recv().await {
            let bye = matches!(m, Msg::Bye);
            if proto::write(&mut tx, &m).await.is_err() {
                break;
            }
            if bye {
                tx.finish().ok();
                tx.stopped().await.ok();
                break;
            }
        }
    });

    let (r2, c2) = (r.clone(), conn.clone());
    tokio::spawn(async move {
        while let Ok(d) = c2.read_datagram().await {
            if d.len() < 6 {
                continue;
            }
            let kind = match d[0] {
                0 => Audio::Voice,
                1 => Audio::System,
                _ => continue,
            };
            r2.sink.audio(id, kind, u32::from_le_bytes(d[1..5].try_into().unwrap()), d.slice(5..));
        }
    });

    let (r2, c2) = (r.clone(), conn.clone());
    tokio::spawn(async move {
        while let Ok(s) = c2.accept_uni().await {
            let r = r2.clone();
            tokio::spawn(async move {
                if let Err(e) = read_video(&r, id, s).await {
                    tracing::debug!("vídeo de {} terminou: {e:#}", id.fmt_short());
                }
            });
        }
    });

    let r = r.clone();
    tokio::spawn(async move {
        let mut bye = false;
        while let Ok(m) = proto::read::<Msg>(&mut rx).await {
            match m {
                Msg::State(state) => drop(r.events.send(Event::State { id, state })),
                Msg::Peers(p) => meet(&r, p, false),
                Msg::Watch(on) => watch_request(&r, id, &conn, on),
                Msg::Got(stream) => {
                    if let Some(v) = r.peers.lock().unwrap().get(&id).and_then(|p| p.viewer.as_ref()).filter(|v| v.flow.stream.load(Relaxed) == stream) {
                        v.flow.got();
                    }
                }
                Msg::KeyFrame => r.need_key.store(true, Relaxed),
                Msg::Bye => {
                    bye = true;
                    break;
                }
            }
        }
        conn.close(0u32.into(), b"fim");
        // Só remove se ainda for esta conexão (ela pode ter sido trocada por uma nova).
        let gone = {
            let mut p = r.peers.lock().unwrap();
            let same = p.get(&id).is_some_and(|p| p.conn.stable_id() == conn.stable_id());
            same && p.remove(&id).is_some()
        };
        if !gone {
            return;
        }
        if !bye && dialed && !r.closed.load(Relaxed) {
            r.events.send(Event::Reconnecting { id }).ok();
            for _ in 0..6 {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if r.closed.load(Relaxed) || r.peers.lock().unwrap().contains_key(&id) {
                    return;
                }
                if let Ok(Ok(())) = tokio::time::timeout(Duration::from_secs(10), dial(&r, id.into())).await {
                    return;
                }
            }
        }
        r.events.send(Event::Left { id }).ok();
    });
}

/// (ida e volta, conexão direta?) do caminho em uso.
fn path(conn: &Connection) -> Option<(Duration, bool)> {
    let paths = conn.paths();
    let p = paths.iter().find(|p| p.is_selected())?;
    Some((p.rtt(), p.is_ip()))
}

fn watch_request(r: &Arc<Inner>, id: EndpointId, conn: &Connection, on: bool) {
    let mut peers = r.peers.lock().unwrap();
    let Some(p) = peers.get_mut(&id) else { return };
    let Some(share) = r.state.lock().unwrap().share.filter(|_| on) else {
        p.viewer = None;
        return;
    };
    // Fila de ~1/4 de segundo: passou disso, pula até o próximo quadro completo.
    let (tx, mut rx) = mpsc::channel::<Packet>((share.fps as usize / 4).max(8));
    let flow = Arc::new(Flow::default());
    p.viewer = Some(Viewer { tx, wait_key: true, dropped: 0, flow: flow.clone() });
    r.need_key.store(true, Relaxed);
    let conn = conn.clone();
    tokio::spawn(async move {
        let mut s = conn.open_uni().await?;
        flow.stream.store(s.id().into(), Relaxed);
        let mut normal = Duration::MAX;
        s.write_all(&[(share.codec == Codec::Hevc) as u8]).await?;
        while let Some(p) = rx.recv().await {
            if let Some((rtt, _)) = path(&conn) {
                normal = normal.min(rtt);
            }
            flow.clear(normal.min(Duration::from_secs(1)), || rx.is_closed()).await;
            flow.going.lock().unwrap().push_back((Instant::now(), p.data.len()));
            let mut h = [0u8; 13];
            h[..4].copy_from_slice(&(p.data.len() as u32).to_le_bytes());
            h[4] = p.key as u8;
            h[5..].copy_from_slice(&p.pts_us.to_le_bytes());
            s.write_all(&h).await?;
            s.write_all(&p.data).await?;
        }
        s.finish()?;
        anyhow::Ok(())
    });
}

async fn read_video(r: &Inner, id: EndpointId, mut s: iroh::endpoint::RecvStream) -> Result<()> {
    let mut c = [0; 1];
    s.read_exact(&mut c).await?;
    let codec = if c[0] == 1 { Codec::Hevc } else { Codec::H264 };
    let stream = s.id().into();
    loop {
        let mut h = [0; 13];
        s.read_exact(&mut h).await?;
        let len = u32::from_le_bytes(h[..4].try_into()?) as usize;
        ensure!(len <= MAX_FRAME, "quadro grande demais");
        let mut data = BytesMut::zeroed(len);
        s.read_exact(&mut data).await?;
        if let Some(p) = r.peers.lock().unwrap().get(&id) {
            p.ctl.send(Msg::Got(stream)).ok();
        }
        r.sink.video(id, codec, Packet { data: data.freeze(), key: h[4] == 1, pts_us: u64::from_le_bytes(h[5..].try_into()?) });
    }
}

#[derive(Clone)]
pub struct Room(Arc<Inner>);

impl Room {
    pub fn name(&self) -> String {
        self.0.name.lock().unwrap().clone()
    }
    pub fn secret(&self) -> [u8; 16] {
        self.0.secret
    }
    pub fn peers(&self) -> Vec<(EndpointId, Profile)> {
        self.0.peers.lock().unwrap().iter().map(|(k, p)| (*k, p.profile.clone())).collect()
    }
    /// Convite com você e mais dois da sala: se você sair, o link continua valendo.
    pub fn invite(&self) -> Invite {
        let mut hosts = vec![self.0.ep.id()];
        hosts.extend(self.0.peers.lock().unwrap().keys().take(2));
        Invite { room: self.0.secret, hosts }
    }
    fn update(&self, f: impl FnOnce(&mut State)) {
        let peers = self.0.peers.lock().unwrap();
        let mut s = self.0.state.lock().unwrap();
        f(&mut s);
        for p in peers.values() {
            p.ctl.send(Msg::State(s.clone())).ok();
        }
    }
    pub fn set_audio(&self, muted: bool, deafened: bool) {
        self.update(|s| (s.muted, s.deafened) = (muted, deafened));
    }
    pub fn set_share(&self, share: Option<ShareInfo>) {
        for p in self.0.peers.lock().unwrap().values_mut() {
            p.viewer = None;
        }
        self.0.need_key.store(true, Relaxed);
        self.update(|s| s.share = share);
    }
    pub fn watch(&self, id: EndpointId, on: bool) {
        self.tell(id, Msg::Watch(on));
    }
    pub fn request_key(&self, id: EndpointId) {
        self.tell(id, Msg::KeyFrame);
    }
    fn tell(&self, id: EndpointId, m: Msg) {
        if let Some(p) = self.0.peers.lock().unwrap().get(&id) {
            p.ctl.send(m).ok();
        }
    }

    pub fn send_audio(&self, kind: Audio, opus: &[u8]) {
        let seq = self.0.seq[kind as usize].fetch_add(1, Relaxed);
        let mut b = BytesMut::with_capacity(opus.len() + 5);
        b.extend([kind as u8]);
        b.extend(seq.to_le_bytes());
        b.extend(opus);
        let b = b.freeze();
        for p in self.0.peers.lock().unwrap().values() {
            p.conn.send_datagram(b.clone()).ok();
        }
    }

    pub fn viewers(&self) -> usize {
        self.0.peers.lock().unwrap().values().filter(|p| p.viewer.is_some()).count()
    }
    pub fn needs_key(&self) -> bool {
        self.0.need_key.load(Relaxed)
    }
    /// Para ajustar a qualidade, uma vez por segundo. `Some(bits)` = alguém não acompanhou,
    /// e isto é quanto a rede dele entregou desde a última consulta.
    pub fn congestion(&self) -> Option<u64> {
        let mut peers = self.0.peers.lock().unwrap();
        let slow = peers.values_mut().filter_map(|p| p.viewer.as_mut()).filter_map(|v| {
            let got = v.flow.arrived.swap(0, Relaxed) * 8;
            (std::mem::take(&mut v.dropped) > 0).then_some(got)
        });
        slow.min()
    }
    /// Alguém assiste pelo retransmissor, que é muito mais lento que a conexão direta?
    pub fn relayed(&self) -> bool {
        self.0.peers.lock().unwrap().values().filter(|p| p.viewer.is_some()).any(|p| path(&p.conn).is_some_and(|p| !p.1))
    }
    pub fn send_video(&self, p: Packet) {
        if p.key {
            self.0.need_key.store(false, Relaxed);
        }
        for peer in self.0.peers.lock().unwrap().values_mut() {
            let Some(v) = &mut peer.viewer else { continue };
            if v.wait_key {
                // Ainda escoando o que ficou para trás: pedir quadro completo agora só pioraria.
                if v.tx.capacity() < v.tx.max_capacity() {
                    v.dropped += 1;
                    continue;
                }
                if !p.key {
                    self.0.need_key.store(true, Relaxed);
                    continue;
                }
            }
            match v.tx.try_send(p.clone()) {
                Ok(()) => v.wait_key = false,
                Err(mpsc::error::TrySendError::Full(_)) => {
                    v.wait_key = true;
                    v.dropped += 1;
                }
                Err(_) => peer.viewer = None,
            }
        }
    }

    /// (latência em ms, conexão direta?) até a pessoa.
    pub fn link(&self, id: EndpointId) -> Option<(u32, bool)> {
        let conn = self.0.peers.lock().unwrap().get(&id)?.conn.clone();
        path(&conn).map(|(rtt, direct)| (rtt.as_millis() as u32, direct))
    }

    pub fn leave(&self) {
        if self.0.closed.swap(true, Relaxed) {
            return;
        }
        for (_, p) in self.0.peers.lock().unwrap().drain() {
            p.ctl.send(Msg::Bye).ok();
        }
    }
}
