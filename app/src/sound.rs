//! Liga as opções de som da tela ao motor de áudio.
use crate::control::{Shared, list};
use crate::{App, Modal, Page, Sound, keys, platform};
use iroh::EndpointId;
use nexus_core::store;
use nexus_core::voice::chime::{self, Chime, Theme};
use nexus_core::voice::mic::{TEST_OFF, TEST_RECORDING};
use nexus_core::voice::{Clean, Delay, Entry, Filter, Listen, Person, Quality, Speak, Tone, Trouble};
use slint::{ComponentHandle, Model, SharedString};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

/// Faixa do medidor: -60 dB a 0.
fn bar(level: f32) -> f32 {
    (nexus_core::voice::dsp::to_db(level) / 60.0 + 1.0).clamp(0.0, 1.0)
}
fn at<T: Copy, const N: usize>(all: [T; N], i: i32) -> T {
    all[(i.max(0) as usize).min(N - 1)]
}
fn pos<T: PartialEq, const N: usize>(all: [T; N], x: T) -> i32 {
    all.iter().position(|a| *a == x).unwrap_or(0) as i32
}

impl Shared {
    pub fn show_sound(&self, g: &Sound) {
        let st = self.store.lock().unwrap();
        let d = &st.data.sound;
        let (s, l) = (d.speak, d.listen);
        g.set_volume(l.volume);
        g.set_even(l.even);
        g.set_duck(l.duck as i32);
        g.set_tone(pos(Tone::ALL, l.tone));
        g.set_spatial(l.spatial);
        g.set_mono(l.mono);
        g.set_delay(pos(Delay::ALL, l.delay));
        g.set_mic(s.volume);
        g.set_clean(pos(Clean::ALL, s.clean));
        g.set_echo(s.echo);
        g.set_auto(s.auto);
        g.set_entry(pos(Entry::ALL, s.entry));
        g.set_gate_auto(s.gate.is_none());
        g.set_gate(s.gate.unwrap_or(-40.0));
        g.set_filter(pos(Filter::ALL, s.filter));
        g.set_quality(pos(Quality::ALL, s.quality));
        g.set_original(s.original);
        g.set_chimes(d.chimes);
        g.set_alerts(d.chime_volume);
        g.set_reactions(d.reactions);
        g.set_cheers(d.reaction_volume);
        g.set_theme(pos(Theme::ALL, d.theme));
        g.set_enter_muted(d.enter_muted);
        g.set_warn_muted(d.warn_muted);
        g.set_hotkeys(keys::GLOBAL);
        g.set_keys(list(d.keys.iter().map(|k| keys::name(*k).into()).collect()));
        self.mixer.set_listen(l);
        self.talk.set_speak(s);
        for (id, p) in &st.data.people {
            self.mixer.set_person(*id, *p);
        }
        drop(st);
        self.show_routes(g);
    }

    fn read_sound(&self, g: &Sound) {
        let listen = Listen {
            volume: g.get_volume(),
            even: g.get_even(),
            duck: g.get_duck().max(0) as usize,
            tone: at(Tone::ALL, g.get_tone()),
            spatial: g.get_spatial(),
            mono: g.get_mono(),
            delay: at(Delay::ALL, g.get_delay()),
        };
        let speak = Speak {
            volume: g.get_mic(),
            clean: at(Clean::ALL, g.get_clean()),
            echo: g.get_echo(),
            auto: g.get_auto(),
            entry: at(Entry::ALL, g.get_entry()),
            gate: (!g.get_gate_auto()).then(|| g.get_gate()),
            filter: at(Filter::ALL, g.get_filter()),
            quality: at(Quality::ALL, g.get_quality()),
            original: g.get_original(),
        };
        self.mixer.set_listen(listen);
        if speak != self.talk.speak() {
            self.talk.set_speak(speak);
        }
        let mut st = self.store.lock().unwrap();
        let d = &mut st.data.sound;
        *d = store::Sound {
            speak,
            listen,
            chimes: g.get_chimes(),
            chime_volume: g.get_alerts(),
            reactions: g.get_reactions(),
            reaction_volume: g.get_cheers(),
            theme: at(Theme::ALL, g.get_theme()),
            enter_muted: g.get_enter_muted(),
            warn_muted: g.get_warn_muted(),
            route: d.route,
            keys: d.keys,
        };
        st.touch();
    }

    pub fn show_devices(&self, g: &Sound, (mut i, mut o): (Vec<String>, Vec<String>)) {
        let st = self.store.lock().unwrap();
        for v in [&mut i, &mut o] {
            v.dedup();
            v.insert(0, "Padrão do sistema".into());
        }
        let at = |v: &[String], n: &str| if n.is_empty() { 0 } else { v.iter().position(|x| x == n).unwrap_or(0) as i32 };
        g.set_input(at(&i, &st.data.input));
        g.set_output(at(&o, &st.data.output));
        g.set_inputs(list(i.into_iter().map(Into::into).collect()));
        g.set_outputs(list(o.into_iter().map(Into::into).collect()));
    }

    /// Android: por onde dá para tocar agora. Muda quando um fone entra ou sai.
    fn show_routes(&self, g: &Sound) {
        let kinds = platform::routes();
        let want = self.store.lock().unwrap().data.sound.route;
        let name = |k: &i32| SharedString::from(["Automático", "Alto-falante", "No ouvido", "Fone com fio", "Bluetooth (com microfone)"][(*k).clamp(0, 4) as usize]);
        g.set_route(kinds.iter().position(|k| *k == want).unwrap_or(0) as i32);
        g.set_routes(list(kinds.iter().map(name).collect()));
        *self.routes.lock().unwrap() = kinds;
    }

    pub fn bind_sound(self: &Arc<Self>, ui: &crate::MainWindow) {
        let g = ui.global::<Sound>();
        macro_rules! on {
            ($ev:ident, |$s:ident, $g:ident $(, $p:ident)*| $body:expr) => {{
                let $s = self.clone();
                g.$ev(move |$($p),*| {
                    let Some(u) = $s.ui.upgrade() else { return };
                    #[allow(unused_variables)]
                    let $g = u.global::<Sound>();
                    $body
                });
            }};
        }
        on!(on_changed, |s, g| s.read_sound(&g));
        on!(on_devices_changed, |s, g| {
            let pick = |m: slint::ModelRc<SharedString>, i: i32| if i <= 0 { String::new() } else { m.row_data(i as usize).unwrap_or_default().into() };
            let mut st = s.store.lock().unwrap();
            st.data.input = pick(g.get_inputs(), g.get_input());
            st.data.output = pick(g.get_outputs(), g.get_output());
            st.touch();
            drop(st);
            s.restart_voice();
        });
        on!(on_route_changed, |s, g| {
            let k = s.routes.lock().unwrap().get(g.get_route().max(0) as usize).copied().unwrap_or(0);
            let mut st = s.store.lock().unwrap();
            st.data.sound.route = k;
            st.touch();
            drop(st);
            s.restart_voice();
        });
        on!(on_talk, |s, g, on| s.talk.push.store(on, Relaxed));
        on!(on_toggle_test, |s, g| {
            if s.talk.test() == TEST_OFF {
                s.talk.start_test();
                g.set_test(TEST_RECORDING as i32);
                s.need_voice(false);
            } else {
                s.talk.stop_test();
                s.mixer.hush();
            }
        });
        on!(on_sample, |s, g| {
            s.need_voice(true);
            let d = s.store.lock().unwrap().data.sound.clone();
            s.mixer.play(chime::render(Chime::Sample, d.theme), d.chime_volume.max(0.3), None);
        });
        on!(on_capture_key, |s, g, i| {
            g.set_capturing(i);
            let s = s.clone();
            std::thread::spawn(move || s.capture_key(i as usize));
        });
        on!(on_clear_key, |s, g, i| s.set_key(i as usize, 0));

        let s = self.clone();
        ui.global::<App>().on_set_person(move |id, voice, screen, muted| {
            let Ok(id) = id.parse::<EndpointId>() else { return };
            let p = Person { voice, screen, muted };
            s.mixer.set_person(id, p);
            s.store.lock().unwrap().set_person(id, p);
            s.refresh_people();
        });
        if keys::GLOBAL {
            let s = Arc::downgrade(self);
            std::thread::Builder::new().name("nexus-teclas".into()).spawn(move || watch_keys(s)).unwrap();
        }
    }

    fn capture_key(self: &Arc<Self>, i: usize) {
        // Espera soltar o que estava apertado e depois pega a próxima tecla.
        let wait = |want: bool| (0..500).find_map(|_| {
            std::thread::sleep(Duration::from_millis(10));
            let k = keys::capture();
            (k.is_some() == want).then_some(k)
        });
        let got = wait(false).and_then(|_| wait(true)).flatten();
        self.ui(|s, _| s.ui.unwrap().global::<Sound>().set_capturing(-1));
        match got {
            // Esc desiste. Só vale depois de soltar; senão o atalho dispararia nesta mesma vez.
            Some(k) if k != 0x1b => {
                wait(false);
                self.set_key(i, k);
            }
            _ => {}
        }
    }
    fn set_key(self: &Arc<Self>, i: usize, k: keys::Key) {
        self.ui(move |s, _| {
            let mut st = s.store.lock().unwrap();
            st.data.sound.keys[i.min(2)] = k;
            st.touch();
            let names = st.data.sound.keys.iter().map(|k| keys::name(*k).into()).collect();
            drop(st);
            s.ui.unwrap().global::<Sound>().set_keys(list(names));
        });
    }

    /// Um aviso sonoro, se a pessoa quiser avisos.
    pub fn chime(&self, c: Chime) {
        let d = self.store.lock().unwrap().data.sound.clone();
        if d.chimes && d.chime_volume > 0.0 {
            self.mixer.play(chime::render(c, d.theme), d.chime_volume, None);
        }
    }

    /// O som de uma reação. Muitas de uma vez não viram barulho: algumas passam só na tela.
    pub fn cheer(&self, kind: u8) {
        let d = self.store.lock().unwrap().data.sound.clone();
        if d.reactions && d.reaction_volume > 0.0 && !self.mixer.deafened.load(Relaxed) && self.cheers.lock().unwrap().pass() {
            self.mixer.play(chime::reaction(kind), d.reaction_volume, None);
        }
    }

    /// A cada 75 ms, na thread da tela.
    pub fn tick_sound(self: &Arc<Self>) {
        let Some(u) = self.ui.upgrade() else { return };
        let (g, a) = (u.global::<Sound>(), u.global::<App>());
        g.set_level(if self.voice_open() { bar(self.talk.level()) } else { 0.0 });
        let test = self.talk.test();
        if g.get_test() != test as i32 {
            g.set_test(test as i32);
        }
        let shown = a.get_modal() == Modal::Sound || a.get_page() == Page::Settings;
        if test != TEST_OFF && !shown {
            self.talk.stop_test();
            self.mixer.hush();
        }
    }

    /// Uma vez por segundo: avisos do microfone, aparelhos novos e o que ficou por gravar.
    pub fn check_sound(self: &Arc<Self>) {
        self.store.lock().unwrap().flush();
        let Some(u) = self.ui.upgrade() else { return };
        let (g, a) = (u.global::<Sound>(), u.global::<App>());
        let in_room = self.room().is_some();
        if let Some(t) = self.talk.trouble().filter(|_| in_room) {
            match t {
                Trouble::Muted if self.store.lock().unwrap().data.sound.warn_muted => self.toast("Você está falando, mas o microfone está desligado.", true),
                Trouble::Muted => {}
                Trouble::Silent => self.toast("Seu microfone não está captando nada. Veja se ele tem um botão de mudo ou escolha outro nas configurações de som.", true),
                Trouble::Loud => self.toast("Seu microfone está estourando. Abaixe o volume dele no sistema ou fale um pouco mais longe.", true),
            }
        }
        // Fora da sala, o som só fica aberto enquanto há algo para testar.
        if !in_room && self.talk.test() == TEST_OFF && self.mixer.idle() {
            self.close_voice();
        }
        if a.get_modal() == Modal::Sound || a.get_page() == Page::Settings {
            if platform::MOBILE {
                if platform::routes() != *self.routes.lock().unwrap() {
                    self.show_routes(&g);
                }
            } else {
                self.look_for_devices();
            }
        }
    }

    /// Fone plugado com o app aberto aparece na lista.
    pub fn look_for_devices(self: &Arc<Self>) {
        let s = self.clone();
        std::thread::spawn(move || {
            let d = nexus_core::voice::devices();
            let mut old = s.devices.lock().unwrap();
            if *old != d {
                *old = d.clone();
                drop(old);
                s.ui(move |s, _| s.show_devices(&s.ui.unwrap().global::<Sound>(), d));
            }
        });
    }
}

/// Olha as teclas escolhidas cem vezes por segundo durante a chamada; fora dela, dorme.
fn watch_keys(s: std::sync::Weak<Shared>) {
    let mut was = [false; 3];
    while let Some(s) = s.upgrade() {
        if s.room().is_none() {
            drop(s);
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        let set = s.store.lock().unwrap().data.sound.keys;
        let now = set.map(keys::down);
        if now[0] && !was[0] {
            s.toggle_mute();
        }
        if now[1] && !was[1] {
            s.toggle_deafen();
        }
        if now[2] != was[2] {
            s.talk.push.store(now[2], Relaxed);
        }
        was = now;
        drop(s);
        std::thread::sleep(Duration::from_millis(10));
    }
}
