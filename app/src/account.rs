//! A conta Google na tela: entrar, sincronizar, sair e apagar.
use crate::control::{Shared, clock, now, show_photo};
use crate::{App, MainWindow, Modal, Photos, Sound, platform};
use nexus_core::photo;
use nexus_core::sync::{self, Account, Drive, SignedOut};
use slint::ComponentHandle;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

impl Shared {
    fn show_account(self: &Arc<Self>, status: impl Into<String>) {
        let status = status.into();
        self.ui(move |s, a| {
            let st = s.store.lock().unwrap();
            let d = &st.data.account;
            a.set_account_on(d.on);
            a.set_account_email(d.email.as_str().into());
            a.set_account_rooms(d.rooms);
            a.set_account_status(status.into());
        });
    }

    pub fn bind_account(self: &Arc<Self>, ui: &MainWindow) {
        let a = ui.global::<App>();
        a.set_account_ready(platform::account_ready());
        if !a.get_account_ready() {
            return;
        }
        self.show_account("");
        macro_rules! on {
            ($ev:ident, |$s:ident $(, $p:ident)*| $body:expr) => {{
                let s = self.clone();
                a.$ev(move |$($p),*| {
                    let $s = s.clone();
                    // Tudo aqui espera a rede ou a pessoa.
                    std::thread::spawn(move || $body);
                });
            }};
        }
        on!(on_sign_in, |s| s.sign_in());
        let s = self.clone();
        a.on_cancel_sign_in(move || s.sign_in_stop.store(true, Relaxed));
        on!(on_sync_now, |s| s.sync(true));
        on!(on_set_account_rooms, |s, on| s.sync_rooms(on));
        on!(on_sign_out, |s| {
            let _one = s.syncing.lock().unwrap();
            s.forget_account();
        });
        on!(on_wipe_account, |s| s.wipe_account());

        let s = Arc::downgrade(self);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(5));
            // Ao abrir, busca o que mudou nos outros aparelhos; depois, só quando algo muda aqui.
            let mut first = true;
            loop {
                let Some(s) = s.upgrade() else { return };
                let (on, due) = {
                    let st = s.store.lock().unwrap();
                    (st.data.account.on, sync::pending(&st))
                };
                let ok = !on || !(first || due) || s.sync(false);
                first &= !(on && ok);
                drop(s);
                std::thread::sleep(Duration::from_secs(if ok { 30 } else { 300 }));
            }
        });
    }

    fn busy(self: &Arc<Self>, on: bool) {
        self.ui(move |_, a| a.set_account_busy(on));
    }

    fn sign_in(self: &Arc<Self>) {
        let Ok(one) = self.syncing.try_lock() else { return };
        self.sign_in_stop.store(false, Relaxed);
        self.busy(true);
        let r = platform::sign_in(&self.dir, &self.sign_in_stop).and_then(|access| Drive::new(Default::default(), &access).email());
        self.busy(false);
        match r {
            Err(e) => {
                platform::forget_account(&self.dir);
                self.toast(format!("{e}"), true);
            }
            Ok(email) => {
                let mut st = self.store.lock().unwrap();
                let d = &mut st.data.account;
                // Mesma conta de antes: continua de onde parou.
                if d.email != email {
                    *d = Account::default();
                    d.email = email;
                }
                d.on = true;
                st.save();
                drop((st, one));
                self.show_account("");
                self.sync(true);
            }
        }
    }

    /// Falso = não deu; tentar mais tarde.
    fn sync(self: &Arc<Self>, asked: bool) -> bool {
        let _one = self.syncing.lock().unwrap();
        let email = {
            let st = self.store.lock().unwrap();
            if !st.data.account.on {
                return true;
            }
            st.data.account.email.clone()
        };
        self.show_account("Sincronizando…");
        match platform::account_access(&self.dir, &email).and_then(|t| sync::run(&Drive::new(Default::default(), &t), &self.store)) {
            Ok(d) if d.gone => {
                self.forget_account();
                self.toast("Os dados da conta foram apagados em outro aparelho. A sincronização foi desligada aqui.", false);
            }
            Ok(d) => {
                self.show_account(format!("Sincronizado: {}", clock(now())));
                if d.prefs || d.rooms {
                    self.ui(|s, a| {
                        let u = s.ui.unwrap();
                        s.show_prefs(&u);
                        s.show_sound(&u.global::<Sound>());
                        let on = show_photo(&u.global::<Photos>(), 1, photo::round(&s.store.lock().unwrap().photo()));
                        a.set_my_photo(on as i32);
                        s.publish();
                        s.refresh_people();
                    });
                }
            }
            Err(e) => {
                if e.is::<SignedOut>() {
                    let mut st = self.store.lock().unwrap();
                    st.data.account.on = false;
                    st.save();
                }
                tracing::info!("sincronização não concluída");
                self.show_account(format!("{e}"));
                if asked || e.is::<SignedOut>() {
                    self.toast(format!("{e}"), true);
                }
                return e.is::<SignedOut>();
            }
        }
        true
    }

    pub fn sync_rooms(self: &Arc<Self>, on: bool) {
        let one = self.syncing.lock().unwrap();
        let (email, was) = {
            let st = self.store.lock().unwrap();
            (st.data.account.email.clone(), st.data.account.rooms)
        };
        if on == was {
            return;
        }
        // Só conta como desligado depois que as chaves saíram de lá.
        if !on && let Err(e) = platform::account_access(&self.dir, &email).and_then(|t| Drive::new(Default::default(), &t).wipe_rooms()) {
            self.show_account("");
            return self.toast(format!("As salas continuam na conta. {e}"), true);
        }
        let mut st = self.store.lock().unwrap();
        st.data.account.set_rooms(on);
        st.save();
        drop((st, one));
        self.show_account("");
        if on {
            self.sync(true);
        }
    }

    /// Sai só neste aparelho; o que está na conta fica.
    fn forget_account(self: &Arc<Self>) {
        platform::forget_account(&self.dir);
        let mut st = self.store.lock().unwrap();
        st.data.account = Account::default();
        st.save();
        drop(st);
        self.show_account("");
    }

    fn wipe_account(self: &Arc<Self>) {
        let _one = self.syncing.lock().unwrap();
        self.ui(|_, a| a.set_modal(Modal::None));
        self.busy(true);
        let email = self.store.lock().unwrap().data.account.email.clone();
        let r = platform::account_access(&self.dir, &email).and_then(|t| Drive::new(Default::default(), &t).wipe());
        self.busy(false);
        match r {
            // Sai junto: senão a próxima sincronização mandaria tudo de novo.
            Ok(()) => {
                self.forget_account();
                self.toast("Dados apagados da conta. Neste aparelho nada mudou.", false);
            }
            Err(e) => self.toast(format!("Os dados continuam na conta. {e}"), true),
        }
    }
}
