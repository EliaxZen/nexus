//! Liga os botões da tela ao núcleo. Tudo que demora roda no tokio; a tela só é mexida na thread dela.
use crate::view::Screen;
use crate::people;
use crate::{App, ChatLine, Floater, Photos, MainWindow, Modal, Page, Person, RecentRoom, Sound, SourceItem, Theme, platform};
use iroh::EndpointId;
use nexus_core::diag::{self, Fall};
use nexus_core::{chat, photo};
use nexus_core::capture::{self, Area, Sharing, Source};
use nexus_core::invite::Invite;
use nexus_core::proto::{Profile, State};
use nexus_core::room::{Event, Node, Room, Sink};
use nexus_core::share::{FPS, Mode, Plan, Quality, Resolution};
#[cfg(not(target_os = "android"))]
use nexus_core::sender::{self, Notice};
use nexus_core::store::{Recent, Store};
use nexus_core::update::{self, Update};
use nexus_core::video::Codec;
use nexus_core::voice::chime;
use nexus_core::voice::{self, Chime, Mixer, SystemAudio, Talk, Voice};
use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, Timer, TimerMode, VecModel, Weak};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Member {
    profile: Profile,
    state: State,
    away: bool,
    status: String,
    /// Número da foto no cartão; 0 = sem foto.
    card: u64,
    /// A foto desse número já chegou.
    photo: bool,
}

#[derive(Default)]
struct Call {
    room: Option<Room>,
    members: BTreeMap<EndpointId, Member>,
    sharing: Option<Sharing>,
    mobile_share: bool,
    system: Option<SystemAudio>,
}

pub struct Shared {
    pub ui: Weak<MainWindow>,
    rt: tokio::runtime::Runtime,
    pub dir: PathBuf,
    pub store: Mutex<Store>,
    node: tokio::sync::OnceCell<Node>,
    call: Mutex<Call>,
    voice: Mutex<Option<Voice>>,
    pub mixer: Arc<Mixer>,
    pub talk: Arc<Talk>,
    /// Linhas da lista de pessoas; mudam no lugar para não interromper quem arrasta um volume.
    people: Mutex<Vec<Person>>,
    /// Quem acabou de sair e ainda está na tela.
    gone: Mutex<HashMap<SharedString, Instant>>,
    heard: Mutex<BTreeMap<EndpointId, voice::mixer::Heard>>,
    pub devices: Mutex<(Vec<String>, Vec<String>)>,
    /// Quantos sons de reação cabem.
    pub cheers: Mutex<chat::Brake>,
    floats: std::sync::atomic::AtomicU32,
    /// Posição de cada foto em `Photos.list`, a partir de 1. A primeira é a minha.
    photos: Mutex<HashMap<EndpointId, i32>>,
    /// A imagem que está sendo recortada.
    picked: Mutex<Option<photo::RgbImage>>,
    /// Uma conversa com a conta por vez.
    pub syncing: Mutex<()>,
    pub sign_in_stop: std::sync::atomic::AtomicBool,
    pub routes: Mutex<Vec<i32>>,
    /// Ligação telefônica em curso: (microfone, som) como estavam antes dela.
    phone: Mutex<Option<(bool, bool)>>,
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

pub fn now() -> u64 {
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
pub fn list<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

impl Control {
    pub fn new(ui: &MainWindow, dir: PathBuf, link: Option<String>, links: mpsc::Receiver<String>, fall: Option<Fall>) -> Self {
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
            talk: Default::default(),
            people: Default::default(),
            gone: Default::default(),
            heard: Default::default(),
            devices: Default::default(),
            cheers: Mutex::new(chat::Brake::new(4, Duration::from_millis(400))),
            floats: Default::default(),
            photos: Default::default(),
            picked: Default::default(),
            syncing: Default::default(),
            sign_in_stop: Default::default(),
            routes: Default::default(),
            phone: Default::default(),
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
        s.show_sound(&ui.global::<Sound>());
        s.bind(ui);
        s.bind_sound(ui);
        s.bind_account(ui);
        s.bind_report(ui, fall);
        s.listen_platform();
        if let Some(l) = link {
            s.join(l);
        }

        let mut timers = vec![];
        let a = s.clone();
        let t = Timer::default();
        t.start(TimerMode::Repeated, Duration::from_millis(75), move || {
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
            a.refresh_people();
            a.tick_sound();
        });
        timers.push(t);
        let (a, t) = (s.clone(), Timer::default());
        t.start(TimerMode::Repeated, Duration::from_secs(1), move || {
            a.refresh_metrics();
            a.check_sound();
        });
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
        self.s.store.lock().unwrap().flush();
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
    pub fn room(&self) -> Option<Room> {
        self.call.lock().unwrap().room.clone()
    }
    fn profile(&self) -> Profile {
        self.store.lock().unwrap().data.profile.clone().unwrap_or(Profile { name: "Sem nome".into(), color: 0 })
    }
    /// Executa na thread da tela.
    pub fn ui(self: &Arc<Self>, f: impl FnOnce(&Arc<Self>, App) + Send + 'static) {
        let s = self.clone();
        self.ui.upgrade_in_event_loop(move |u| f(&s, u.global::<App>())).ok();
    }
    pub fn toast(self: &Arc<Self>, text: impl Into<String>, error: bool) {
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
        a.set_people(list(vec![]));
        a.set_chat(list(vec![]));
        a.set_floaters(list(vec![]));
        ui.global::<Photos>().set_list(list(vec![Image::default()]));
        ui.global::<Photos>().set_small(list(vec![Image::default()]));
        let mine = st.photo();
        show_photo(&ui.global::<Photos>(), 1, photo::round(&mine)).then(|| a.set_my_photo(1));
        if d.profile.is_some() {
            a.set_page(Page::Home);
        }
        a.set_can_share_audio(platform::inner_sound());
        drop(st);
        self.show_prefs(ui);
    }
    /// O que também pode vir da conta, com o app já aberto.
    pub fn show_prefs(&self, ui: &MainWindow) {
        let a = ui.global::<App>();
        let st = self.store.lock().unwrap();
        let d = &st.data;
        ui.global::<Theme>().set_light(d.light);
        ui.global::<Theme>().set_still(d.still);
        a.set_my_status(d.status.as_str().into());
        a.set_chat_alerts(d.chat_alerts);
        a.set_keep_recent(d.keep_recent);
        if let Some(p) = &d.profile {
            a.set_my_name(p.name.as_str().into());
            a.set_my_initials(initials(&p.name));
            a.set_my_tone(p.color as i32);
        }
        a.set_recent(list(d.recent.iter().map(|r| RecentRoom { name: r.name.as_str().into(), when: ago(r.when).into() }).collect()));
        let q = &d.quality;
        a.set_resolution(Resolution::ALL.iter().position(|r| *r == q.resolution).unwrap_or(0) as i32);
        a.set_fps(FPS.iter().position(|f| *f == q.fps).unwrap_or(0) as i32);
        a.set_mode(Mode::ALL.iter().position(|m| *m == q.mode).unwrap_or(0) as i32);
        a.set_mbps(q.mbps as f32);
        a.set_share_audio(q.audio);
        a.set_own_audio(q.own_audio);
        a.set_rich_audio(q.rich_audio);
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
            st.data.status = a.get_my_status().chars().take(80).collect::<String>().trim().to_owned();
            a.set_my_status(st.data.status.as_str().into());
            st.save();
            drop(st);
            if edit {
                s.publish();
                s.toast("Perfil salvo.", false);
            }
            let l = s.waiting.lock().unwrap().take();
            if let Some(l) = l {
                s.join(l);
            }
        });
        on!(on_pick_photo, |s, a| {
            let s = s.clone();
            // No PC a janela de escolha segura quem a abre.
            std::thread::spawn(move || match platform::pick_photo() {
                Some(Ok(b)) => s.picked(&b),
                Some(Err(e)) => s.toast(format!("Não consegui ler o arquivo: {e}"), true),
                None => {}
            });
        });
        on!(on_use_photo, |s, a| {
            let Some(i) = s.picked.lock().unwrap().take() else { return };
            match photo::crop(&i, a.get_crop_zoom(), a.get_crop_x(), a.get_crop_y()) {
                Ok(b) => s.save_photo(&a, &b),
                Err(e) => s.toast(format!("{e}"), true),
            }
            a.set_modal(Modal::None);
        });
        on!(on_remove_photo, |s, a| s.save_photo(&a, &[]));
        on!(on_set_options, |s, a| {
            let mut st = s.store.lock().unwrap();
            st.data.chat_alerts = a.get_chat_alerts();
            st.data.keep_recent = a.get_keep_recent();
            if !st.data.keep_recent {
                st.data.recent.clear();
                a.set_recent(list(vec![]));
            }
            st.save();
            // Sem salas aqui, também não ficam na conta.
            if !st.data.keep_recent && st.data.account.rooms {
                let s = s.clone();
                std::thread::spawn(move || s.sync_rooms(false));
            }
        });
        on!(on_set_theme, |s, a, light| {
            s.ui.unwrap().global::<Theme>().set_light(light);
            let mut st = s.store.lock().unwrap();
            st.data.light = light;
            st.save();
        });
        on!(on_set_still, |s, a, still| {
            let mut st = s.store.lock().unwrap();
            st.data.still = still;
            st.save();
        });
        on!(on_to_background, |s, a| platform::to_background());
        on!(on_create_room, |s, a, name| {
            // Dá para chegar aqui no meio de uma chamada: a nova substitui a atual.
            s.leave();
            s.create(name.into(), None);
        });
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
        });
        on!(on_send_chat, |s, a, text| {
            let Some(room) = s.room().filter(|_| !text.trim().is_empty()) else { return false };
            if room.say(&text).is_none() {
                s.toast("Calma! Espere um segundo para mandar a próxima.", true);
                return false;
            }
            s.show_chat(&a);
            true
        });
        on!(on_react, |s, a, kind| {
            let kind = kind.clamp(0, chime::REACTIONS as i32 - 1) as u8;
            if s.room().is_some_and(|r| r.react(kind)) {
                s.float(&a, kind, "Você");
                s.cheer(kind);
            }
        });
        on!(on_open_link, |s, a, url| {
            // Só o que o próprio filtro reconhece como endereço da web chega ao sistema.
            if chat::links(&url).first().is_some_and(|u| *u == url.as_str()) {
                platform::open_url(&url);
            }
        });
        on!(on_copy_text, |s, a, text| {
            let ok = platform::copy(&text);
            s.toast(if ok { "Mensagem copiada." } else { "Não consegui copiar." }, !ok);
        });
        on!(on_toggle_mute, |s, a| s.toggle_mute());
        on!(on_toggle_deafen, |s, a| s.toggle_deafen());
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
        on!(on_check_update, |s, a| s.look_for_update(true));
        on!(on_install_update, |s, a| s.install_update());
        on!(on_skip_update, |s, a| {
            let mut st = s.store.lock().unwrap();
            st.data.skipped_update = a.get_update_version().into();
            st.save();
            a.set_modal(Modal::None);
        });
        on!(on_pasted, |s, a| SharedString::from(platform::paste()));

        self.look_for_devices();
    }

    fn bind_report(self: &Arc<Self>, ui: &MainWindow, fall: Option<Fall>) {
        let a = ui.global::<App>();
        if let Some(f) = &fall {
            tracing::warn!("a última sessão terminou mal; etapa: {:?}", f.stage);
            a.set_fell_at(f.stage.as_str().into());
            a.set_report(diag::report(fall.as_ref(), 120).into());
            a.set_modal(Modal::Fell);
        }
        let s = self.clone();
        a.on_open_report(move || {
            let (s2, fall) = (s.clone(), fall.clone());
            std::thread::spawn(move || {
                let r = diag::report(fall.as_ref(), 300);
                s2.ui(move |_, a| {
                    a.set_report(r.into());
                    a.set_modal(Modal::Report);
                });
            });
        });
        let s = self.clone();
        a.on_test_share(move || {
            let s = s.clone();
            s.ui(|_, a| a.set_busy("Testando a transmissão…".into()));
            std::thread::spawn(move || {
                let text = std::env::current_exe().map_or_else(|e| e.to_string(), |me| capture::check(&me).0);
                let r = format!("{text}\n{}", diag::report(None, 120));
                s.ui(move |_, a| {
                    a.set_busy("".into());
                    a.set_report(r.into());
                    a.set_modal(Modal::Report);
                });
            });
        });
        let (s, w) = (self.clone(), ui.as_weak());
        let text = move || w.unwrap().global::<App>().get_report().to_string();
        let t = text.clone();
        a.on_copy_report(move || {
            let ok = platform::copy(&t());
            s.toast(if ok { "Relatório copiado." } else { "Não consegui copiar." }, !ok);
        });
        let (s, t) = (self.clone(), text.clone());
        a.on_export_report(move || match platform::export(&t()) {
            Ok(None) => {}
            Ok(Some(p)) => s.toast(format!("Salvo em {p}"), false),
            Err(e) => s.toast(format!("Não consegui salvar: {e}"), true),
        });
        a.on_send_report(move || platform::open_url(&diag::issue_link(&text())));
        let s = self.clone();
        a.on_erase_logs(move || {
            diag::erase();
            s.toast("Registro apagado.", false);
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
                let known = self.store.lock().unwrap().data.recent.iter().find(|r| r.room == i.room).cloned();
                // Convite novo tem endereços novos; junta com os que já conhecemos.
                self.enter(i, known);
            }
        }
    }

    fn enter(self: &Arc<Self>, mut i: Invite, known: Option<Recent>) {
        if self.room().is_some_and(|r| r.secret() == i.room) {
            return self.ui(|_, a| {
                a.set_modal(Modal::None);
                a.set_page(Page::Room);
            });
        }
        self.leave();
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
        let muted = self.store.lock().unwrap().data.sound.enter_muted;
        self.talk.muted.store(muted, Relaxed);
        self.mixer.deafened.store(false, Relaxed);
        *self.call.lock().unwrap() = Call { room: Some(room.clone()), ..Default::default() };
        self.publish();
        self.remember();
        if muted {
            room.set_audio(true, false);
        }
        if platform::in_call(true) {
            self.start_voice();
        }
        self.ui(move |s, a| {
            a.set_busy("".into());
            a.set_modal(Modal::None);
            a.set_muted(muted);
            a.set_deafened(false);
            a.set_sharing(false);
            a.set_in_call(true);
            a.set_chat_open(false);
            a.set_reacting(false);
            a.set_unread(0);
            s.show_chat(&a);
            s.refresh_room(&a);
            a.set_page(Page::Room);
            s.show_call();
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
                let new = c.members.insert(id, Member { profile, state: State::default(), away: false, status: String::new(), card: 0, photo: false }).is_none();
                drop(c);
                self.remember();
                if new {
                    self.toast(format!("{name} entrou"), false);
                    self.chime(Chime::Joined);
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
                    self.chime(Chime::Left);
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
                match (old.share.is_some(), state.share.is_some()) {
                    (false, true) => self.chime(Chime::ShareOn),
                    (true, false) => self.chime(Chime::ShareOff),
                    _ => {}
                }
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
            Event::Chat(l) => {
                drop(c);
                self.ui(move |s, a| {
                    s.show_chat(&a);
                    let alert = a.get_chat_alerts();
                    if alert {
                        platform::flash();
                    }
                    if !a.get_chat_seen() {
                        a.set_unread(a.get_unread() + 1);
                    }
                    if alert && !a.get_chat_seen() {
                        let short: String = l.text.replace('\n', " ").chars().take(80).collect();
                        s.toast(format!("{}: {short}", l.author.name), false);
                    }
                });
            }
            Event::Past => {
                drop(c);
                self.ui(|s, a| s.show_chat(&a));
            }
            Event::Card { id, card } => {
                if let Some(m) = c.members.get_mut(&id) {
                    m.profile = card.profile;
                    m.status = card.status;
                    if std::mem::replace(&mut m.card, card.photo) != card.photo {
                        m.photo = false;
                        if card.photo != 0 && let Some(r) = &c.room {
                            r.want_photo(id);
                        }
                    }
                }
            }
            Event::Photo { id, data } => {
                drop(c);
                let Some(p) = photo::round(&data) else { return };
                self.ui(move |s, a| {
                    let u = s.ui.unwrap();
                    let g = u.global::<Photos>();
                    let mut all = s.photos.lock().unwrap();
                    // Quem entra e sai sem parar não enche a memória.
                    let next = all.len() as i32 + 2;
                    if next > 64 && !all.contains_key(&id) {
                        return;
                    }
                    let at = *all.entry(id).or_insert(next);
                    drop(all);
                    if show_photo(&g, at, Some(p)) {
                        if let Some(m) = s.call.lock().unwrap().members.get_mut(&id) {
                            // Pode ter sido removida enquanto chegava.
                            m.photo = m.card != 0;
                        }
                        s.refresh_people();
                        s.show_chat(&a);
                    }
                });
            }
            // Número desconhecido é de uma versão mais nova.
            Event::Reaction { id, kind } if kind < chime::REACTIONS => {
                let Some(name) = c.members.get(&id).map(|m| m.profile.name.clone()) else { return };
                drop(c);
                if !self.store.lock().unwrap().data.people.get(&id).is_some_and(|p| p.muted) {
                    self.cheer(kind);
                }
                self.ui(move |s, a| s.float(&a, kind, &name));
            }
            Event::Reaction { .. } => {}
        }
    }

    /// Conta aos outros como eu apareço agora.
    pub fn publish(self: &Arc<Self>) {
        let Some(r) = self.room() else { return };
        let st = self.store.lock().unwrap();
        let (status, photo) = (st.data.status.clone(), st.photo());
        drop(st);
        if let Err(e) = r.set_card(self.profile(), status.clone(), photo.into()) {
            // Só se alguém trocou o arquivo por fora: segue sem a foto.
            tracing::warn!("foto recusada: {e}");
            r.set_card(self.profile(), status, Default::default()).ok();
        }
    }
    fn picked(self: &Arc<Self>, b: &[u8]) {
        match photo::open(b) {
            Err(e) => self.toast(format!("{e}"), true),
            Ok(i) => {
                let px = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(i.as_raw(), i.width(), i.height());
                *self.picked.lock().unwrap() = Some(i);
                self.ui(move |_, a| {
                    a.set_crop_image(Image::from_rgb8(px));
                    a.set_crop_zoom(1.0);
                    a.set_crop_x(0.5);
                    a.set_crop_y(0.5);
                    a.set_modal(Modal::Photo);
                });
            }
        }
    }
    fn save_photo(self: &Arc<Self>, a: &App, b: &[u8]) {
        if let Err(e) = self.store.lock().unwrap().set_photo(b) {
            return self.toast(format!("Não consegui guardar a foto: {e}"), true);
        }
        let on = show_photo(&self.ui.unwrap().global::<Photos>(), 1, photo::round(b));
        a.set_my_photo(on as i32);
        self.publish();
        self.refresh_people();
        self.show_chat(a);
    }
    /// Onde está a foto de alguém, se houver.
    fn photo_of(&self, id: EndpointId, c: &Call) -> i32 {
        c.members.get(&id).filter(|m| m.photo).and_then(|_| self.photos.lock().unwrap().get(&id).copied()).unwrap_or(0)
    }

    fn float(&self, a: &App, kind: u8, name: &str) {
        /// Um pouco mais que `Theme.float`.
        const FLOAT: Duration = Duration::from_millis(2700);
        let model = a.get_floaters();
        let Some(m) = model.as_any().downcast_ref::<VecModel<Floater>>() else { return };
        // Na tela cheia de reações, as mais antigas cedem o lugar.
        if m.row_count() >= 16 {
            m.remove(0);
        }
        let n = self.floats.fetch_add(1, Relaxed);
        // A proporção áurea espalha sem repetir o lugar das últimas.
        m.push(Floater { id: n as i32, kind: kind as i32, name: name.into(), x: (n as f32 * 0.618_034).fract() });
        Timer::single_shot(FLOAT, move || {
            if let Some(m) = model.as_any().downcast_ref::<VecModel<Floater>>()
                && let Some(i) = m.iter().position(|f| f.id == n as i32)
            {
                m.remove(i);
            }
        });
    }

    fn show_chat(&self, a: &App) {
        let Some(room) = self.room() else { return };
        let c = self.call.lock().unwrap();
        let v = chat_rows(&room.lines(), room.me(), |id| if id == room.me() { a.get_my_photo() } else { self.photo_of(id, &c) });
        drop(c);
        let model = a.get_chat();
        let Some(m) = model.as_any().downcast_ref::<VecModel<ChatLine>>() else { return };
        // O comum é uma a mais no fim: só ela aparece, sem redesenhar o resto.
        if v.len() == m.row_count() + 1 && m.iter().zip(&v).all(|(x, y)| same_line(&x, y)) {
            m.extend(v.into_iter().last());
        } else {
            m.set_vec(v);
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
            self.phone.lock().unwrap().take();
            self.ui(|s, a| {
                // Outra sala pode já ter tomado o lugar.
                if s.room().is_none() {
                    a.set_in_call(false);
                    if a.get_page() == Page::Room {
                        a.set_page(Page::Home);
                    }
                }
            });
            // Fechar o som leva alguns instantes: não segura a tela.
            let s = self.clone();
            std::thread::spawn(move || {
                if s.room().is_none() {
                    s.close_voice();
                    platform::in_call(false);
                }
            });
        }
    }

    pub fn toggle_mute(self: &Arc<Self>) {
        let on = !self.talk.muted.load(Relaxed);
        self.set_audio(on, self.mixer.deafened.load(Relaxed));
        self.chime(if on { Chime::MicOff } else { Chime::MicOn });
    }
    pub fn toggle_deafen(self: &Arc<Self>) {
        let on = !self.mixer.deafened.load(Relaxed);
        self.set_audio(self.talk.muted.load(Relaxed), on);
        self.chime(if on { Chime::SoundOff } else { Chime::SoundOn });
    }
    fn set_audio(self: &Arc<Self>, muted: bool, deafened: bool) {
        self.talk.muted.store(muted, Relaxed);
        self.mixer.deafened.store(deafened, Relaxed);
        if let Some(r) = self.room() {
            r.set_audio(muted, deafened);
        }
        self.show_call();
        self.ui(move |_, a| {
            a.set_muted(muted);
            a.set_deafened(deafened);
        });
    }
    /// Atualiza a notificação da chamada no Android.
    fn show_call(&self) {
        if let Some(r) = self.room() {
            platform::call_state(&r.name(), self.talk.muted.load(Relaxed), self.mixer.deafened.load(Relaxed));
        }
    }
    /// Botões da notificação e ligação telefônica: chegam de qualquer thread, também com o app fechado na tela.
    fn listen_platform(self: &Arc<Self>) {
        let s = Arc::downgrade(self);
        platform::on_action(move |x| {
            let Some(s) = s.upgrade() else { return };
            if let platform::Action::Photo(b) = x {
                return s.picked(&b);
            }
            if s.room().is_none() {
                return;
            }
            match x {
                platform::Action::Photo(_) => {}
                platform::Action::Mute => s.toggle_mute(),
                platform::Action::Deafen => s.toggle_deafen(),
                platform::Action::Leave => {
                    s.leave();
                    s.ui(|_, a| a.set_modal(Modal::None));
                }
                platform::Action::Phone(true) => {
                    let mut p = s.phone.lock().unwrap();
                    if p.is_none() {
                        *p = Some((s.talk.muted.load(Relaxed), s.mixer.deafened.load(Relaxed)));
                        drop(p);
                        s.set_audio(true, true);
                    }
                }
                platform::Action::Phone(false) => {
                    let old = s.phone.lock().unwrap().take();
                    if let Some((m, d)) = old {
                        s.set_audio(m, d);
                        // Outra ligação pode ter tomado o microfone.
                        s.start_voice();
                    }
                }
            }
        });
    }

    fn start_voice(self: &Arc<Self>) {
        self.open_voice(false);
    }
    /// Trocou de aparelho ou de rota: reabre, se estiver aberto.
    pub fn restart_voice(self: &Arc<Self>) {
        if self.room().is_some() || self.voice_open() {
            self.open_voice(false);
        }
    }
    /// Para testar som ou microfone fora de uma sala.
    pub fn need_voice(self: &Arc<Self>, only_out: bool) {
        // Na sala já está aberto; se só a saída estiver, o teste precisa abrir o microfone também.
        if self.room().is_none() && !(only_out && self.voice_open()) {
            self.open_voice(only_out);
        }
    }
    pub fn voice_open(&self) -> bool {
        self.voice.try_lock().map_or(true, |v| v.is_some())
    }
    pub fn close_voice(&self) {
        let Ok(mut v) = self.voice.try_lock() else { return };
        let old = v.take();
        drop(v);
        if old.is_some() {
            std::thread::spawn(move || drop(old));
        }
    }
    fn open_voice(self: &Arc<Self>, only_out: bool) {
        let s = self.clone();
        std::thread::spawn(move || {
            let mut slot = s.voice.lock().unwrap();
            *slot = None; // solta o microfone antes de abrir de novo
            let room = s.room();
            let (input, output, route) = {
                let st = s.store.lock().unwrap();
                (st.data.input.clone(), st.data.output.clone(), st.data.sound.route)
            };
            let call = platform::use_route(if room.is_some() { route } else { 0 });
            let dev = voice::Devices { input, output, call, deaf: only_out && room.is_none() };
            // Fora da sala não há a quem mandar.
            let r = room.clone();
            let v = Voice::start(dev, s.mixer.clone(), s.talk.clone(), Arc::new(move |k, at, d: &[u8]| if let Some(r) = &r { r.send_audio(k, at, d) }));
            if s.room().map(|r| r.secret()) != room.map(|r| r.secret()) {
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
            let q = quality(a);
            platform::start_share(room, q.audio.then(|| q.audio_kbps()), (plan.width, plan.height, plan.fps), plan.bitrate, move |now| {
                let on = now.is_some();
                s.chime(if on { Chime::ShareOn } else { Chime::ShareOff });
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
            let only = src.process.filter(|_| q.own_audio);
            std::thread::spawn(move || {
                let s2 = s.clone();
                let r = std::env::current_exe().map_err(Into::into).and_then(|me| {
                    Sharing::start(&me, room.clone(), src, area, q, move |n| {
                        let text = match n {
                            Notice::Recovered => return s2.toast("O codificador da placa de vídeo falhou. A transmissão continua com outro.", true),
                            Notice::Ended => "A transmissão terminou: a janela foi fechada ou a captura parou.",
                            Notice::Failed => "A transmissão parou por uma falha no vídeo. A conversa continua.",
                            Notice::Killed => sender::KILLED,
                        };
                        s2.toast(text, true);
                        s2.stop_share();
                    })
                });
                match r {
                    Err(e) => {
                        tracing::error!("transmissão: {e:#}");
                        s.toast(e.to_string(), true);
                    }
                    Ok(sh) => {
                        let (i, soft) = (sh.info, sh.encoder == "libx264");
                        let system = q.audio.then(|| voice::system_audio(q.audio_kbps(), only, Arc::new(move |k, at, d: &[u8]| room.send_audio(k, at, d)))).flatten();
                        let mut c = s.call.lock().unwrap();
                        // Pode ter caído nesse meio-tempo: o aviso já foi, e não há o que mostrar como no ar.
                        let live = c.room.is_some() && !sh.over();
                        if live {
                            (c.sharing, c.system) = (Some(sh), system);
                            s.ui(|_, a| a.set_sharing(true));
                        }
                        drop(c);
                        if !live {
                            return s.ui(|_, a| a.set_busy("".into()));
                        }
                        s.toast(
                            if soft && cfg!(windows) { "No ar, mas sem a placa de vídeo: 4K pode engasgar.".to_owned() } else { format!("No ar em {}×{}, até {} FPS", i.width, i.height, i.fps) },
                            soft && cfg!(windows),
                        );
                        s.chime(Chime::ShareOn);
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
        if !cfg!(target_os = "android") {
            self.chime(Chime::ShareOff);
        }
        self.ui(|_, a| a.set_sharing(false));
    }

    // ---- o que muda sozinho na tela ----

    fn refresh_room(&self, a: &App) {
        if let Some(r) = self.room() {
            a.set_room_name(r.name().into());
            a.set_invite_link(r.invite().link().into());
            a.set_no_chat(r.without_chat().join(", ").into());
        }
    }

    pub fn refresh_people(&self) {
        let Some(u) = self.ui.upgrade() else { return };
        let mut v = vec![];
        let c = self.call.lock().unwrap();
        if let Some(room) = &c.room {
            let me = self.profile();
            let muted = self.talk.muted.load(Relaxed);
            let sharing = c.sharing.is_some() || c.mobile_share;
            let status = |share: bool, muted: bool, deaf: bool, own: &str| if share { "Compartilhando a tela" } else if deaf { "Sem ouvir a chamada" } else if muted { "Microfone desligado" } else if own.is_empty() { "Na conversa" } else { own }.to_owned();
            v.push(Person {
                initials: initials(&me.name),
                name: me.name.into(),
                tone: me.color as i32,
                me: true,
                muted,
                sharing,
                speaking: !muted && self.talk.speaking(),
                status: status(sharing, muted, self.mixer.deafened.load(Relaxed), &self.store.lock().unwrap().data.status).into(),
                photo: u.global::<App>().get_my_photo(),
                voice: 1.0,
                screen: 1.0,
                ..Default::default()
            });
            let heard = self.heard.lock().unwrap();
            for (id, m) in &c.members {
                let p = self.mixer.person(*id);
                let link = match (room.link(*id), heard.get(id)) {
                    (Some((ms, direct)), h) => {
                        let sound = h.map_or(String::new(), |h| format!(" · {}% de perda · {} ms de espera", h.lost, h.wait_ms));
                        // A ida e volta oscila a cada consulta; de 5 em 5 a tela não pisca.
                        format!("{} ms{} · {}", ms.next_multiple_of(5), sound, if direct { "conexão direta" } else { "via retransmissor" })
                    }
                    _ => String::new(),
                };
                v.push(Person {
                    id: id.to_string().into(),
                    name: m.profile.name.as_str().into(),
                    initials: initials(&m.profile.name),
                    tone: m.profile.color as i32,
                    me: false,
                    muted: m.state.muted,
                    sharing: m.state.share.is_some(),
                    speaking: !p.muted && self.mixer.speaking(*id),
                    status: if m.away { "Reconectando…".into() } else { status(m.state.share.is_some(), m.state.muted, m.state.deafened, &m.status) }.into(),
                    photo: self.photo_of(*id, &c),
                    voice: p.voice,
                    screen: p.screen,
                    silenced: p.muted,
                    link: link.into(),
                    leaving: false,
                });
            }
        }
        let live = c.room.is_some();
        drop(c);
        let mut last = self.people.lock().unwrap();
        if live {
            v = people::with_leaving(&last, v, &mut self.gone.lock().unwrap(), Instant::now());
        }
        if v == *last {
            return;
        }
        if let Some(m) = u.global::<App>().get_people().as_any().downcast_ref::<VecModel<Person>>() {
            people::sync(m, &v);
        }
        *last = v;
    }

    fn refresh_metrics(self: &Arc<Self>) {
        if self.voice.try_lock().is_ok_and(|v| v.as_ref().is_some_and(|v| v.lost())) {
            self.start_voice();
        }
        let (Some(u), Some(room)) = (self.ui.upgrade(), self.room()) else { return };
        let a = u.global::<App>();
        let n = room.peers();
        let heard: BTreeMap<_, _> = n.iter().filter_map(|(id, _)| Some((*id, self.mixer.heard(*id)?))).collect();
        for (id, h) in &heard {
            room.heard(*id, h.lost);
        }
        *self.heard.lock().unwrap() = heard;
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

/// Põe a foto na posição `at`. Falso = não há foto que preste.
pub fn show_photo(g: &Photos, at: i32, p: Option<[photo::Pixels; 2]>) -> bool {
    let Some(p) = p else { return false };
    let at = at as usize - 1;
    for ((n, px), model) in p.iter().zip([g.get_list(), g.get_small()]) {
        let i = Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(px, *n, *n));
        let Some(m) = model.as_any().downcast_ref::<VecModel<Image>>() else { return false };
        if at < m.row_count() {
            m.set_row_data(at, i);
        } else {
            m.push(i);
        }
    }
    true
}

/// Mensagens seguidas da mesma pessoa, em até cinco minutos, ficam sob um nome só.
fn chat_rows(v: &[chat::Line], me: EndpointId, photo: impl Fn(EndpointId) -> i32) -> Vec<ChatLine> {
    let mut last: Option<&chat::Line> = None;
    v.iter()
        .map(|l| {
            let head = last.replace(l).is_none_or(|p| p.from != l.from || p.past != l.past || p.author != l.author || l.at.abs_diff(p.at) > 300);
            ChatLine {
                name: l.author.name.as_str().into(),
                initials: initials(&l.author.name),
                tone: l.author.color as i32,
                photo: photo(l.from),
                me: l.from == me,
                time: clock(l.at).into(),
                text: l.text.as_str().into(),
                links: list(chat::links(&l.text).into_iter().map(SharedString::from).collect()),
                head,
                past: l.past,
            }
        })
        .collect()
}
/// Sem `links`: cada lista é um modelo próprio, e a comparação delas é por endereço.
fn same_line(a: &ChatLine, b: &ChatLine) -> bool {
    (&a.name, &a.time, &a.text, a.head, a.past, a.me, a.photo) == (&b.name, &b.time, &b.text, b.head, b.past, b.me, b.photo)
}
/// Hora do dia; de outro dia, com a data.
pub fn clock(at: u64) -> String {
    use jiff::{Timestamp, tz::TimeZone};
    // Sem saber o fuso, melhor nenhuma hora do que a errada.
    let (Ok(t), Ok(tz)) = (Timestamp::from_second(at as i64), TimeZone::try_system()) else { return String::new() };
    let (t, now) = (t.to_zoned_datetime(tz.clone()), Timestamp::now().to_zoned_datetime(tz));
    t.strftime(if t.date() == now.date() { "%H:%M" } else { "%d/%m %H:%M" }).to_string()
}

fn quality(a: &App) -> Quality {
    let at = |i: i32, n: usize| (i.max(0) as usize).min(n - 1);
    Quality {
        resolution: Resolution::ALL[at(a.get_resolution(), 5)],
        fps: FPS[at(a.get_fps(), FPS.len())],
        mode: Mode::ALL[at(a.get_mode(), 4)],
        mbps: a.get_mbps() as u32,
        audio: a.get_share_audio(),
        own_audio: a.get_own_audio(),
        rich_audio: a.get_rich_audio(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mensagens_seguidas_ficam_sob_um_nome_so() {
        let id = |i| iroh::SecretKey::from_bytes(&[i; 32]).public();
        let l = |who, at, past| chat::Line { id: at, from: id(who), author: Profile { name: "Ana Beatriz".into(), color: 1 }, at, text: "veja https://a.com".into(), past };
        let v = chat_rows(&[l(1, 10, true), l(1, 20, false), l(1, 30, false), l(2, 40, false), l(2, 900, false)], id(2), |_| 0);
        assert_eq!(v.iter().map(|x| (x.head, x.me)).collect::<Vec<_>>(), [(true, false), (true, false), (false, false), (true, true), (true, true)]);
        // 10 s depois de 1970 é outro dia em qualquer fuso; agora é hoje.
        assert_eq!((v[0].time.len(), clock(chat::now()).len()), (11, 5));
        assert_eq!((v[0].initials.as_str(), v[0].links.row_count()), ("AB", 1));
    }
}
