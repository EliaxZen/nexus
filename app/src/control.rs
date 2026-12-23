//! Liga os botões da tela ao núcleo. Tudo que demora roda no tokio; a tela só é mexida na thread dela.
use crate::view::Screen;
use crate::{App, MainWindow, Modal, Page, Person, RecentRoom, SourceItem, Theme, platform};
use iroh::EndpointId;
use nexus_core::capture::{self, Area, Sharing, Source};
use nexus_core::invite::Invite;
use nexus_core::proto::{Profile, State};
use nexus_core::room::{Event, Node, Room, Sink};
use nexus_core::share::{FPS, Mode, Plan, Quality, Resolution};
use nexus_core::store::{Recent, Store};
use nexus_core::update::{self, Update};
use nexus_core::video::Codec;
use nexus_core::voice::{self, Mixer, SystemAudio, Voice};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel, Weak};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct Member {
    profile: Profile,
    state: State,
    away: bool,
}

#[derive(Default)]
struct Call {
    room: Option<Room>,
    members: BTreeMap<EndpointId, Member>,
    sharing: Option<Sharing>,
    mobile_share: bool,
    system: Option<SystemAudio>,
}

struct Shared {
    ui: Weak<MainWindow>,
    rt: tokio::runtime::Runtime,
    dir: PathBuf,
    store: Mutex<Store>,
    node: tokio::sync::OnceCell<Node>,
    call: Mutex<Call>,
    voice: Mutex<Option<Voice>>,
    mixer: Arc<Mixer>,
    muted: Arc<AtomicBool>,
    screen: Arc<Screen>,
    sources: Mutex<Vec<Source>>,
    update: Mutex<Option<Update>>,
    /// Convite aberto antes de a pessoa dizer o nome.
    waiting: Mutex<Option<String>>,
}

#[derive(Clone)]
pub struct Control {
    s: Arc<Shared>,
    _timers: Rc<Vec<Timer>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
fn initials(n: &str) -> SharedString {
    let i: String = n.split_whitespace().take(2).filter_map(|w| w.chars().next()).flat_map(char::to_uppercase).collect();
    if i.is_empty() { "?".into() } else { i.into() }
}
fn ago(t: u64) -> String {
    match now().saturating_sub(t) / 60 {
        0..=1 => "Agora há pouco".into(),
        m @ 2..60 => format!("Há {m} min"),
        m if m < 120 => "Há 1 hora".into(),
        m if m < 1440 => format!("Há {} horas", m / 60),
        m if m < 2880 => "Há 1 dia".into(),
        m => format!("Há {} dias", m / 1440),
    }
}
fn list<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

impl Control {
    pub fn new(ui: &MainWindow, dir: PathBuf, link: Option<String>, links: mpsc::Receiver<String>) -> Self {
        let store = Store::open(&dir);
        let mixer = Arc::new(Mixer::default());
        let s = Arc::new(Shared {
            ui: ui.as_weak(),
            rt: tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().build().unwrap(),
            dir,
            store: Mutex::new(store),
            node: Default::default(),
            call: Default::default(),
            voice: Default::default(),
            screen: Screen::new(ui.as_weak(), mixer.clone()),
            mixer,
            muted: Default::default(),
            sources: Default::default(),
            update: Default::default(),
            waiting: Default::default(),
        });
        let w = Arc::downgrade(&s);
        *s.screen.ask_key.lock().unwrap() = Some(Box::new(move |id| {
            if let Some(r) = w.upgrade().and_then(|s| s.room()) {
                r.request_key(id);
            }
        }));
        // Prepara a conexão já na abertura, para entrar na sala sem espera.
        let s2 = s.clone();
        s.rt.spawn(async move {
            if let Err(e) = s2.node().await {
                tracing::warn!("rede: {e:#}");
            }
        });
        s.show_settings(ui);
        s.bind(ui);
        if let Some(l) = link {
            s.join(l);
        }

        let mut timers = vec![];
        let (a, mut last) = (s.clone(), vec![]);
        let t = Timer::default();
        t.start(TimerMode::Repeated, Duration::from_millis(150), move || {
            while let Ok(l) = links.try_recv() {
                if l == platform::MIC_READY {
                    a.start_voice();
                    continue;
                }
                if let Some(u) = a.ui.upgrade() {
                    u.window().set_minimized(false);
                }
                if !l.is_empty() {
                    a.join(l);
                }
            }
            a.refresh_people(&mut last);
        });
        timers.push(t);
        let (a, t) = (s.clone(), Timer::default());
        t.start(TimerMode::Repeated, Duration::from_secs(1), move || a.refresh_metrics());
        timers.push(t);
        let a = s.clone();
        s.rt.spawn(async move {
            tokio::time::sleep(Duration::from_secs(4)).await;
            loop {
                a.look_for_update(false);
                tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
            }
        });
        Self { s, _timers: Rc::new(timers) }
    }

    pub fn shutdown(&self) {
        self.s.leave();
        if let Some(n) = self.s.node.get() {
            // Dá tempo do "saí" chegar aos outros.
            self.s.rt.block_on(async { tokio::time::timeout(Duration::from_millis(800), n.close()).await.ok() });
        }
    }
}

impl Shared {
    async fn node(&self) -> anyhow::Result<&Node> {
        let key = self.store.lock().unwrap().key();
        self.node.get_or_try_init(|| Node::start(key)).await
    }
    fn room(&self) -> Option<Room> {
        self.call.lock().unwrap().room.clone()
    }
    fn profile(&self) -> Profile {
        self.store.lock().unwrap().data.profile.clone().unwrap_or(Profile { name: "Sem nome".into(), color: 0 })
    }
    /// Executa na thread da tela.
    fn ui(self: &Arc<Self>, f: impl FnOnce(&Arc<Self>, App) + Send + 'static) {
        let s = self.clone();
        self.ui.upgrade_in_event_loop(move |u| f(&s, u.global::<App>())).ok();
    }
    fn toast(self: &Arc<Self>, text: impl Into<String>, error: bool) {
        let text: String = text.into();
        self.ui(move |s, a| {
            let t = SharedString::from(text);
            a.set_toast_error(error);
            a.set_toast(t.clone());
            let w = s.ui.clone();
            Timer::single_shot(Duration::from_millis(if error { 6000 } else { 2800 }), move || {
                if let Some(u) = w.upgrade().filter(|u| u.global::<App>().get_toast() == t) {
                    u.global::<App>().set_toast("".into());
                }
            });
        });
    }

    fn show_settings(&self, ui: &MainWindow) {
        let a = ui.global::<App>();
        let st = self.store.lock().unwrap();
        let d = &st.data;
        a.set_mobile(platform::MOBILE);
        a.set_version(nexus_core::VERSION.into());
        ui.global::<Theme>().set_light(d.light);
        if let Some(p) = &d.profile {
            a.set_my_name(p.name.as_str().into());
            a.set_my_initials(initials(&p.name));
            a.set_my_tone(p.color as i32);
            a.set_page(Page::Home);
        }
        a.set_recent(list(d.recent.iter().map(|r| RecentRoom { name: r.name.as_str().into(), when: ago(r.when).into() }).collect()));
        let q = &d.quality;
        a.set_resolution(Resolution::ALL.iter().position(|r| *r == q.resolution).unwrap_or(0) as i32);
        a.set_fps(FPS.iter().position(|f| *f == q.fps).unwrap_or(0) as i32);
        a.set_mode(Mode::ALL.iter().position(|m| *m == q.mode).unwrap_or(0) as i32);
        a.set_mbps(q.mbps as f32);
        a.set_share_audio(q.audio);
        a.set_noise(d.noise);
    }
    fn show_devices(&self, a: &App, (mut i, mut o): (Vec<String>, Vec<String>)) {
        let st = self.store.lock().unwrap();
        for v in [&mut i, &mut o] {
            v.dedup();
            v.insert(0, "Padrão do sistema".into());
        }
        let at = |v: &[String], n: &str| if n.is_empty() { 0 } else { v.iter().position(|x| x == n).unwrap_or(0) as i32 };
        a.set_input(at(&i, &st.data.input));
        a.set_output(at(&o, &st.data.output));
        a.set_inputs(list(i.into_iter().map(Into::into).collect()));
        a.set_outputs(list(o.into_iter().map(Into::into).collect()));
    }

    fn bind(self: &Arc<Self>, ui: &MainWindow) {
        let a = ui.global::<App>();
        macro_rules! on {
            ($ev:ident, |$s:ident, $a:ident $(, $p:ident)*| $body:expr) => {{
                let $s = self.clone();
                a.$ev(move |$($p),*| {
                    let Some(u) = $s.ui.upgrade() else { return Default::default() };
                    #[allow(unused_variables)]
                    let $a = u.global::<App>();
                    $body
                });
            }};
        }
        on!(on_save_profile, |s, a| {
            let p = Profile { name: a.get_my_name().into(), color: a.get_my_tone() as u8 }.clean();
            a.set_my_name(p.name.as_str().into());
            a.set_my_initials(initials(&p.name));
            let mut st = s.store.lock().unwrap();
            let edit = st.data.profile.replace(p).is_some();
            st.save();
            drop(st);
            if edit {
                s.toast("Perfil salvo. Vale a partir da próxima sala.", false);
            }
            let l = s.waiting.lock().unwrap().take();
            if let Some(l) = l {
                s.join(l);
            }
        });
        on!(on_set_theme, |s, a, light| {
            s.ui.unwrap().global::<Theme>().set_light(light);
            let mut st = s.store.lock().unwrap();
            st.data.light = light;
            st.save();
        });
        on!(on_create_room, |s, a, name| s.create(name.into(), None));
        on!(on_join, |s, a, code| s.join(code.into()));
        on!(on_join_recent, |s, a, i| {
            let r = s.store.lock().unwrap().data.recent.get(i as usize).cloned();
            if let Some(r) = r {
                s.enter(Invite { room: r.room, hosts: r.hosts.clone() }, Some(r));
            }
        });
        on!(on_clear_recent, |s, a| {
            let mut st = s.store.lock().unwrap();
            st.data.recent.clear();
            st.save();
            a.set_recent(list(vec![]));
        });
        on!(on_leave, |s, a| {
            s.leave();
            a.set_modal(Modal::None);
            a.set_page(Page::Home);
        });
        on!(on_toggle_mute, |s, a| s.set_audio(!s.muted.load(Relaxed), s.mixer.deafened.load(Relaxed)));
        on!(on_toggle_deafen, |s, a| s.set_audio(s.muted.load(Relaxed), !s.mixer.deafened.load(Relaxed)));
        on!(on_open_share, |s, a| {
            let v = capture::sources();
            a.set_sources(list(
                v.iter()
                    .map(|x| SourceItem {
                        title: x.title.as_str().into(),
                        detail: format!("{}×{} · {} Hz", x.width, x.height, x.hz).into(),
                        window: matches!(x.target, capture::Target::Window(_)),
                    })
                    .collect(),
            ));
            *s.sources.lock().unwrap() = v;
            a.set_source(0);
            a.set_area(0);
            s.show_plan(&a);
            a.set_modal(Modal::Share);
        });
        on!(on_quality_changed, |s, a| {
            let mut st = s.store.lock().unwrap();
            st.data.quality = quality(&a);
            st.save();
            drop(st);
            s.show_plan(&a);
        });
        on!(on_start_share, |s, a| s.start_share(&a));
        on!(on_stop_share, |s, a| s.stop_share());
        on!(on_watch, |s, a, id| s.watch(id.parse().ok()));
        on!(on_copy_invite, |s, a| {
            if platform::copy(&a.get_invite_link()) {
                a.set_modal(Modal::None);
                s.toast("Link copiado!", false);
            } else {
                s.toast("Não consegui copiar o link.", true);
            }
        });
        on!(on_send_invite, |s, a| platform::send(&a.get_invite_link()));
        on!(on_audio_changed, |s, a| {
            let pick = |m: ModelRc<SharedString>, i: i32| if i <= 0 { String::new() } else { m.row_data(i as usize).unwrap_or_default().into() };
            let mut st = s.store.lock().unwrap();
            st.data.input = pick(a.get_inputs(), a.get_input());
            st.data.output = pick(a.get_outputs(), a.get_output());
            st.data.noise = a.get_noise();
            st.save();
            drop(st);
            if s.room().is_some() {
                s.start_voice();
            }
        });
        on!(on_check_update, |s, a| s.look_for_update(true));
        on!(on_install_update, |s, a| s.install_update());
        on!(on_skip_update, |s, a| {
            let mut st = s.store.lock().unwrap();
            st.data.skipped_update = a.get_update_version().into();
            st.save();
            a.set_modal(Modal::None);
        });
        on!(on_pasted, |s, a| SharedString::from(platform::paste()));

        // Listar aparelhos de som pode demorar: fora da thread da tela.
        let s = self.clone();
        std::thread::spawn(move || {
            let d = voice::devices();
            s.ui(move |s, a| s.show_devices(&a, d));
        });
    }

    // ---- sala ----

    fn create(self: &Arc<Self>, name: String, again: Option<Recent>) {
        let s = self.clone();
        self.rt.spawn(async move {
            match s.node().await {
                Err(e) => s.fail(e),
                Ok(n) => {
                    let sink: Arc<dyn Sink> = s.screen.clone();
                    let (room, rx) = match again {
                        Some(r) => n.reopen(r.room, &r.name, s.profile(), sink),
                        None => n.create(&name, s.profile(), sink),
                    };
                    s.entered(room, rx);
                }
            }
        });
    }

    fn join(self: &Arc<Self>, text: String) {
        match Invite::parse(&text) {
            Err(e) => self.toast(format!("{e}"), true),
            Ok(i) => {
                if self.store.lock().unwrap().data.profile.is_none() {
                    *self.waiting.lock().unwrap() = Some(text);
                    return self.toast("Convite recebido! Diga seu nome para entrar.", false);
                }
                if self.room().is_some_and(|r| r.secret() == i.room) {
                    return;
                }
                let known = self.store.lock().unwrap().data.recent.iter().find(|r| r.room == i.room).cloned();
                // Convite novo tem endereços novos; junta com os que já conhecemos.
                self.enter(i, known);
            }
        }
    }

    fn enter(self: &Arc<Self>, mut i: Invite, known: Option<Recent>) {
        if self.room().is_some() {
            self.leave();
        }
        if let Some(k) = &known {
            i.hosts.extend(k.hosts.iter().filter(|h| !i.hosts.contains(h)).copied().collect::<Vec<_>>());
        }
        self.ui(|_, a| a.set_busy("Conectando…".into()));
        let s = self.clone();
        self.rt.spawn(async move {
            let r = async {
                let n = s.node().await?;
                n.join(&i, s.profile(), s.screen.clone()).await
            };
            match (r.await, known) {
                (Ok((room, rx)), _) => s.entered(room, rx),
                // Sala conhecida e vazia: abre e espera os outros.
                (Err(_), Some(k)) => s.create(k.name.clone(), Some(k)),
                (Err(e), None) => s.fail(e),
            }
        });
    }

    fn fail(self: &Arc<Self>, e: anyhow::Error) {
        self.ui(|_, a| a.set_busy("".into()));
        self.toast(format!("{e}"), true);
    }

    fn entered(self: &Arc<Self>, room: Room, mut rx: tokio::sync::mpsc::UnboundedReceiver<Event>) {
        self.muted.store(false, Relaxed);
        self.mixer.deafened.store(false, Relaxed);
        *self.call.lock().unwrap() = Call { room: Some(room.clone()), ..Default::default() };
        self.remember();
        if platform::in_call(true) {
            self.start_voice();
        }
        self.ui(move |s, a| {
            a.set_busy("".into());
            a.set_modal(Modal::None);
            a.set_muted(false);
            a.set_deafened(false);
            a.set_sharing(false);
            s.refresh_room(&a);
            a.set_page(Page::Room);
        });
        let s = self.clone();
        self.rt.spawn(async move {
            while let Some(e) = rx.recv().await {
                // A sala pode ter sido trocada enquanto isso.
                if s.room().is_none_or(|r| r.secret() != room.secret()) {
                    break;
                }
                s.on_event(e);
            }
        });
    }

    fn on_event(self: &Arc<Self>, e: Event) {
        let mut c = self.call.lock().unwrap();
        match e {
            Event::Joined { id, profile } => {
                let name = profile.name.clone();
                let new = c.members.insert(id, Member { profile, state: State::default(), away: false }).is_none();
                drop(c);
                self.remember();
                if new {
                    self.toast(format!("{name} entrou"), false);
                }
                self.ui(|s, a| s.refresh_room(&a));
            }
            Event::Left { id } => {
                let m = c.members.remove(&id);
                drop(c);
                self.mixer.remove(id);
                if self.screen.watching() == Some(id) {
                    self.watch(None);
                }
                if let Some(m) = m {
                    self.toast(format!("{} saiu", m.profile.name), false);
                }
                self.ui(|s, a| s.refresh_room(&a));
            }
            Event::Reconnecting { id } => {
                if let Some(m) = c.members.get_mut(&id) {
                    m.away = true;
                }
                drop(c);
                if self.screen.watching() == Some(id) {
                    self.watch(None);
                }
            }
            Event::State { id, state } => {
                let Some(m) = c.members.get_mut(&id) else { return };
                let old = std::mem::replace(&mut m.state, state.clone());
                drop(c);
                match (old.share, state.share) {
                    // Alguém começou a transmitir e a tela está livre: já mostra.
                    (a, Some(_)) if a != state.share && self.screen.watching().is_none_or(|w| w == id) => self.watch(Some(id)),
                    (Some(_), None) if self.screen.watching() == Some(id) => {
                        let next = self.call.lock().unwrap().members.iter().find(|(_, m)| m.state.share.is_some()).map(|(i, _)| *i);
                        self.watch(next);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Guarda a sala com quem está nela, para o "Entrar" funcionar depois.
    fn remember(self: &Arc<Self>) {
        let Some(room) = self.room() else { return };
        let mut hosts: Vec<_> = room.peers().into_iter().map(|(id, _)| id).collect();
        let mut st = self.store.lock().unwrap();
        if let Some(old) = st.data.recent.iter().find(|r| r.room == room.secret()) {
            let me = self.node.get().map(|n| n.id());
            hosts.extend(old.hosts.iter().filter(|h| !hosts.contains(h) && Some(**h) != me).copied().collect::<Vec<_>>());
        }
        hosts.truncate(6);
        st.remember(Recent { name: room.name(), room: room.secret(), hosts, when: now() });
        drop(st);
        self.ui(|s, a| {
            let st = s.store.lock().unwrap();
            a.set_recent(list(st.data.recent.iter().map(|r| RecentRoom { name: r.name.as_str().into(), when: ago(r.when).into() }).collect()));
        });
    }

    fn leave(self: &Arc<Self>) {
        self.stop_share();
        self.watch(None);
        let c = std::mem::take(&mut *self.call.lock().unwrap());
        if let Some(r) = c.room {
            r.leave();
            for id in c.members.keys() {
                self.mixer.remove(*id);
            }
            *self.voice.lock().unwrap() = None;
            platform::in_call(false);
        }
    }

    fn set_audio(self: &Arc<Self>, muted: bool, deafened: bool) {
        self.muted.store(muted, Relaxed);
        self.mixer.deafened.store(deafened, Relaxed);
        if let Some(r) = self.room() {
            r.set_audio(muted, deafened);
        }
        self.ui(move |_, a| {
            a.set_muted(muted);
            a.set_deafened(deafened);
        });
    }

    fn start_voice(self: &Arc<Self>) {
        let Some(room) = self.room() else { return };
        let s = self.clone();
        std::thread::spawn(move || {
            let opt = {
                let st = s.store.lock().unwrap();
                voice::Options { input: st.data.input.clone(), output: st.data.output.clone(), noise: st.data.noise }
            };
            let mut slot = s.voice.lock().unwrap();
            *slot = None; // solta o microfone antes de abrir de novo
            let secret = room.secret();
            let v = Voice::start(opt, s.mixer.clone(), s.muted.clone(), Arc::new(move |k, d| room.send_audio(k, d)));
            if s.room().is_none_or(|r| r.secret() != secret) {
                return;
            }
            if let Some(p) = &v.problem {
                s.toast(p.clone(), true);
            }
            *slot = Some(v);
        });
    }

    // ---- telas ----

    fn watch(self: &Arc<Self>, id: Option<EndpointId>) {
        let old = self.screen.watching();
        let room = self.room();
        if let (Some(r), Some(o)) = (&room, old.filter(|o| Some(*o) != id)) {
            r.watch(o, false);
        }
        self.screen.watch(id);
        if let (Some(r), Some(i)) = (&room, id) {
            r.watch(i, true);
        }
        let name = id.and_then(|i| self.call.lock().unwrap().members.get(&i).map(|m| m.profile.name.clone())).unwrap_or_default();
        self.ui(move |_, a| {
            a.set_has_frame(false);
            a.set_frame(Default::default());
            a.set_metrics("".into());
            a.set_watching(name.into());
            a.set_watching_id(id.map(|i| i.to_string()).unwrap_or_default().into());
        });
    }

    fn plan(&self, a: &App) -> Option<(Plan, Option<Source>)> {
        let q = quality(a);
        #[cfg(target_os = "android")]
        {
            let (w, h, hz) = platform::display();
            // O codificador do celular entrega H.264; é o que todo aparelho tem.
            return Some((Plan { codec: Codec::H264, ..q.plan((w, h), hz) }, None));
        }
        #[allow(unreachable_code)]
        {
            let src = self.sources.lock().unwrap().get(a.get_source() as usize)?.clone();
            Some((capture::plan(&src, Area::ALL[a.get_area().clamp(0, 3) as usize], &q), Some(src)))
        }
    }

    fn show_plan(&self, a: &App) {
        let Some((p, _)) = self.plan(a) else {
            a.set_share_plan("Nada para transmitir".into());
            return;
        };
        let mb = p.bitrate.div_ceil(1_000_000);
        let n = self.call.lock().unwrap().members.len().max(1) as u64;
        a.set_share_plan(format!("{}×{} · {} FPS · {} Mbps · {}", p.width, p.height, p.fps, mb, if p.codec == Codec::Hevc { "HEVC" } else { "H.264" }).into());
        // O retransmissor é muito lento para tela; melhor saber antes.
        let slow: Vec<_> = self.room().map_or(vec![], |r| r.peers().into_iter().filter(|(id, _)| r.link(*id).is_some_and(|l| !l.1)).map(|(_, p)| p.name).collect());
        if !slow.is_empty() {
            return a.set_share_warning(format!("{} está sem conexão direta com você. Vai funcionar, mas com imagem bem mais simples: prefira 720p.", slow.join(", ")).into());
        }
        a.set_share_warning(if n > 1 { format!("Com as {n} pessoas da sala assistindo, usa até {} Mbps do seu upload.", mb * n) } else { format!("Usa até {mb} Mbps do seu upload para cada pessoa assistindo.") }.into());
    }

    fn start_share(self: &Arc<Self>, a: &App) {
        let (Some(room), Some((plan, src))) = (self.room(), self.plan(a)) else { return };
        a.set_modal(Modal::None);
        #[cfg(target_os = "android")]
        {
            _ = src;
            let (s, r) = (self.clone(), room.clone());
            platform::start_share(room, (plan.width, plan.height, plan.fps), plan.bitrate, move |now| {
                let on = now.is_some();
                r.set_share(now.map(|(width, height, fps)| nexus_core::proto::ShareInfo { width, height, fps, codec: Codec::H264 }));
                s.call.lock().unwrap().mobile_share = on;
                s.ui(move |_, a| a.set_sharing(on));
            });
        }
        #[cfg(not(target_os = "android"))]
        {
            _ = plan;
            let (Some(src), q, area) = (src, quality(a), Area::ALL[a.get_area().clamp(0, 3) as usize]) else { return };
            a.set_busy("Preparando a transmissão…".into());
            let s = self.clone();
            std::thread::spawn(move || {
                let s2 = s.clone();
                let r = Sharing::start(room.clone(), src, area, q, move || {
                    s2.toast("A transmissão terminou: a janela foi fechada ou a captura parou.", true);
                    s2.stop_share();
                });
                match r {
                    Err(e) => {
                        tracing::error!("transmissão: {e:#}");
                        s.toast("Não consegui transmitir. Atualize o driver da placa de vídeo ou tente uma resolução menor.", true);
                    }
                    Ok(sh) => {
                        let (i, soft) = (sh.info, sh.encoder == "libx264");
                        tracing::info!("transmitindo {}x{} a {} FPS com {}", i.width, i.height, i.fps, sh.encoder);
                        let system = q.audio.then(|| voice::system_audio(Arc::new(move |k: nexus_core::room::Audio, d: &[u8]| room.send_audio(k, d)))).flatten();
                        let mut c = s.call.lock().unwrap();
                        if c.room.is_some() {
                            (c.sharing, c.system) = (Some(sh), system);
                        }
                        drop(c);
                        s.toast(
                            if soft && cfg!(windows) { "No ar, mas sem a placa de vídeo: 4K pode engasgar.".to_owned() } else { format!("No ar em {}×{}, até {} FPS", i.width, i.height, i.fps) },
                            soft && cfg!(windows),
                        );
                        s.ui(|_, a| a.set_sharing(true));
                    }
                }
                s.ui(|_, a| a.set_busy("".into()));
            });
        }
    }

    fn stop_share(self: &Arc<Self>) {
        let mut c = self.call.lock().unwrap();
        c.system = None;
        let was = c.sharing.take().is_some() | std::mem::take(&mut c.mobile_share);
        let room = c.room.clone();
        drop(c);
        if !was {
            return;
        }
        #[cfg(target_os = "android")]
        platform::stop_share();
        if let Some(r) = room {
            r.set_share(None);
        }
        self.ui(|_, a| a.set_sharing(false));
    }

    // ---- o que muda sozinho na tela ----

    fn refresh_room(&self, a: &App) {
        if let Some(r) = self.room() {
            a.set_room_name(r.name().into());
            a.set_invite_link(r.invite().link().into());
        }
    }

    fn refresh_people(&self, last: &mut Vec<Person>) {
        let c = self.call.lock().unwrap();
        if c.room.is_none() {
            if !std::mem::take(last).is_empty()
                && let Some(u) = self.ui.upgrade()
            {
                u.global::<App>().set_people(list(vec![]));
            }
            return;
        }
        let me = self.profile();
        let muted = self.muted.load(Relaxed);
        let sharing = c.sharing.is_some() || c.mobile_share;
        let status = |share: bool, muted: bool, deaf: bool| if share { "Compartilhando a tela" } else if deaf { "Sem ouvir a chamada" } else if muted { "Microfone desligado" } else { "Na conversa" };
        let mut v = vec![Person {
            id: "".into(),
            initials: initials(&me.name),
            name: me.name.into(),
            tone: me.color as i32,
            me: true,
            muted,
            sharing,
            speaking: self.voice.try_lock().is_ok_and(|v| v.as_ref().is_some_and(|v| v.speaking())),
            status: status(sharing, muted, self.mixer.deafened.load(Relaxed)).into(),
        }];
        for (id, m) in &c.members {
            v.push(Person {
                id: id.to_string().into(),
                name: m.profile.name.as_str().into(),
                initials: initials(&m.profile.name),
                tone: m.profile.color as i32,
                me: false,
                muted: m.state.muted,
                sharing: m.state.share.is_some(),
                speaking: self.mixer.speaking(*id),
                status: if m.away { "Reconectando…" } else { status(m.state.share.is_some(), m.state.muted, m.state.deafened) }.into(),
            });
        }
        drop(c);
        if v != *last {
            if let Some(u) = self.ui.upgrade() {
                u.global::<App>().set_people(list(v.clone()));
            }
            *last = v;
        }
    }

    fn refresh_metrics(self: &Arc<Self>) {
        if self.voice.try_lock().is_ok_and(|v| v.as_ref().is_some_and(|v| v.lost())) {
            self.start_voice();
        }
        let (Some(u), Some(room)) = (self.ui.upgrade(), self.room()) else { return };
        let a = u.global::<App>();
        let n = room.peers();
        let worst = n.iter().filter_map(|(id, _)| room.link(*id)).max_by_key(|l| l.0);
        a.set_connection(
            match worst {
                None => "Só você na sala".into(),
                Some((ms, direct)) => format!("{} na sala · {ms} ms · {}", n.len() + 1, if direct { "conexão direta" } else { "via retransmissor" }),
            }
            .into(),
        );
        if let Some(id) = self.screen.watching() {
            let f = self.screen.stats.frames.swap(0, Relaxed);
            let b = self.screen.stats.bytes.swap(0, Relaxed);
            if let Some(i) = self.call.lock().unwrap().members.get(&id).and_then(|m| m.state.share) {
                a.set_metrics(format!("{}×{} · {f} FPS · {:.0} Mbps", i.width, i.height, b as f64 * 8.0 / 1e6).into());
            }
        }
    }

    // ---- atualização ----

    fn look_for_update(self: &Arc<Self>, asked: bool) {
        let s = self.clone();
        std::thread::spawn(move || {
            if asked {
                s.ui(|_, a| a.set_update_status("Procurando…".into()));
            }
            let r = update::check();
            let msg = match &r {
                Ok(Some(_)) => "",
                Ok(None) => "Você já está na versão mais nova.",
                Err(_) => "Não consegui verificar agora. Confira a internet e tente de novo.",
            };
            if asked {
                s.ui(move |_, a| a.set_update_status(msg.into()));
            }
            let Ok(Some(u)) = r else { return };
            let skipped = s.store.lock().unwrap().data.skipped_update == u.version;
            // Não interrompe uma conversa: aparece na próxima verificação.
            if !asked && (skipped || s.room().is_some()) {
                return;
            }
            *s.update.lock().unwrap() = Some(u.clone());
            s.ui(move |_, a| {
                a.set_update_version(u.version.into());
                a.set_update_notes(u.notes.into());
                a.set_update_progress(-1.0);
                a.set_modal(Modal::Update);
            });
        });
    }

    fn install_update(self: &Arc<Self>) {
        let Some(u) = self.update.lock().unwrap().clone() else { return };
        let s = self.clone();
        self.ui(|_, a| {
            a.set_update_progress(0.0);
            a.set_update_status("Baixando…".into());
        });
        std::thread::spawn(move || {
            let mut shown = 0.0;
            let s2 = s.clone();
            let r = u
                .download(&s.dir.join("updates"), move |p| {
                    if p - shown > 0.01 {
                        shown = p;
                        s2.ui(move |_, a| a.set_update_progress(p));
                    }
                })
                .and_then(|p| platform::install(&p));
            match r {
                Ok(()) if platform::MOBILE => s.ui(|_, a| {
                    a.set_update_progress(-1.0);
                    a.set_update_status("Confirme a instalação na tela do Android.".into());
                }),
                Ok(()) => {
                    slint::invoke_from_event_loop(|| drop(slint::quit_event_loop())).ok();
                }
                Err(e) => {
                    tracing::warn!("atualização: {e:#}");
                    let m = format!("{e}");
                    s.ui(move |_, a| {
                        a.set_update_progress(-1.0);
                        a.set_update_status(m.into());
                    });
                }
            }
        });
    }
}

fn quality(a: &App) -> Quality {
    let at = |i: i32, n: usize| (i.max(0) as usize).min(n - 1);
    Quality {
        resolution: Resolution::ALL[at(a.get_resolution(), 5)],
        fps: FPS[at(a.get_fps(), FPS.len())],
        mode: Mode::ALL[at(a.get_mode(), 4)],
        mbps: a.get_mbps() as u32,
        audio: a.get_share_audio(),
    }
}
