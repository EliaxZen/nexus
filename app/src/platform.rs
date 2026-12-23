//! O que muda de um sistema para o outro.

/// Recado que chega pelo mesmo canal dos convites.
pub const MIC_READY: &str = "!microfone";

/// O que chega de fora da tela do app: notificação da chamada e telefone (Android).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub enum Action {
    Mute,
    Deafen,
    Leave,
    /// Uma ligação telefônica começou ou terminou.
    Phone(bool),
    /// A imagem escolhida na galeria.
    Photo(Vec<u8>),
}

#[cfg(not(target_os = "android"))]
pub use desktop::*;
#[cfg(target_os = "android")]
pub use mobile::*;

#[cfg(not(target_os = "android"))]
mod desktop {
    use anyhow::{Context, Result};
    use nexus_core::sync;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::time::Duration;

    pub const MOBILE: bool = false;

    /// `None` = já havia uma janela aberta e ela recebeu o link.
    /// O arquivo `aberto` guarda a porta e uma senha aleatória, para outros programas não mandarem links.
    pub fn single_instance(dir: &Path, link: Option<&str>) -> Option<mpsc::Receiver<String>> {
        std::fs::create_dir_all(dir).ok();
        let file = dir.join("aberto");
        if let Ok(s) = std::fs::read_to_string(&file)
            && let Some((port, pass)) = s.split_once(' ')
            && let Ok(port) = port.parse::<u16>()
            && let Ok(mut c) = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(400))
        {
            c.set_read_timeout(Some(Duration::from_secs(1))).ok();
            writeln!(c, "{pass} {}", link.unwrap_or("")).ok();
            let mut ok = String::new();
            BufReader::new(c).read_line(&mut ok).ok();
            if ok.trim() == "nexus" {
                return None;
            }
        }
        let (tx, rx) = mpsc::channel();
        if let Ok(l) = TcpListener::bind("127.0.0.1:0") {
            let pass = format!("{:032x}", rand::random::<u128>());
            std::fs::write(&file, format!("{} {pass}", l.local_addr().unwrap().port())).ok();
            std::thread::spawn(move || {
                for c in l.incoming().flatten() {
                    c.set_read_timeout(Some(Duration::from_secs(1))).ok();
                    let mut line = String::new();
                    let mut r = BufReader::new(std::io::Read::take(&c, 4096));
                    if r.read_line(&mut line).is_ok()
                        && let Some((p, link)) = line.trim_end().split_once(' ')
                        && p == pass
                    {
                        (&c).write_all(b"nexus\n").ok();
                        tx.send(link.to_owned()).ok();
                    }
                }
            });
        }
        Some(rx)
    }

    pub fn copy(text: &str) -> bool {
        // No Linux a área de transferência morre com o objeto; mantém um só vivo.
        thread_local!(static C: std::cell::RefCell<Option<arboard::Clipboard>> = std::cell::RefCell::new(arboard::Clipboard::new().ok()));
        C.with_borrow_mut(|c| c.as_mut().is_some_and(|c| c.set_text(text).is_ok()))
    }
    pub fn paste() -> String {
        arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default().trim().to_owned()
    }
    pub fn send(_: &str) {}
    /// Devolve se o som já pode abrir.
    pub fn in_call(_: bool) -> bool {
        true
    }
    pub fn routes() -> Vec<i32> {
        vec![]
    }
    /// Devolve se o som deve abrir como ligação.
    pub fn use_route(_: i32) -> bool {
        false
    }
    pub fn inner_sound() -> bool {
        true
    }
    /// Grava na pasta de downloads e devolve o caminho.
    pub fn export(text: &str) -> std::io::Result<Option<String>> {
        let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(std::env::temp_dir);
        let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let p = dir.join(format!("nexus-relatorio-{when}.txt"));
        std::fs::write(&p, text)?;
        Ok(Some(p.display().to_string()))
    }
    pub fn open_url(url: &str) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
            use windows::core::{HSTRING, w};
            ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL);
        }
        #[cfg(not(windows))]
        std::process::Command::new("xdg-open").arg(url).spawn().ok();
    }
    /// O login pede um cofre do sistema para guardar o acesso.
    pub fn account_ready() -> bool {
        cfg!(windows) && sync::client().is_some()
    }
    /// Abre o navegador e espera a pessoa. Devolve o acesso.
    pub fn sign_in(dir: &Path, stop: &AtomicBool) -> Result<String> {
        let (c, e) = (sync::client().context("Esta versão não tem login.")?, sync::Ends::default());
        let (login, url) = sync::Login::begin(&e, c)?;
        open_url(&url);
        let t = login.finish(&e, c, stop)?;
        vault::put(dir, &t.refresh)?;
        Ok(t.access)
    }
    pub fn account_access(dir: &Path, _email: &str) -> Result<String> {
        let c = sync::client().context("Esta versão não tem login.")?;
        sync::renew(&sync::Ends::default(), c, &vault::get(dir).ok_or(sync::SignedOut)?)
    }
    pub fn forget_account(dir: &Path) {
        vault::del(dir);
    }
    /// Gerenciador de Credenciais do Windows, cifrado com a conta do usuário. Um registro por pasta de dados.
    #[cfg(windows)]
    mod vault {
        use std::path::Path;
        use windows::Win32::Security::Credentials::{CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW};
        use windows::core::{HSTRING, PWSTR};

        fn name(dir: &Path) -> HSTRING {
            HSTRING::from(format!("NEXUS/Google/{}", dir.display()))
        }
        pub fn put(dir: &Path, s: &str) -> anyhow::Result<()> {
            let (n, b) = (name(dir), s.as_bytes());
            let c = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: PWSTR(n.as_ptr() as *mut _),
                CredentialBlobSize: b.len() as u32,
                CredentialBlob: b.as_ptr() as *mut _,
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                ..Default::default()
            };
            unsafe { CredWriteW(&c, 0) }.map_err(|e| anyhow::anyhow!("O Windows não guardou o acesso: {}", e.code()))
        }
        pub fn get(dir: &Path) -> Option<String> {
            let mut p = std::ptr::null_mut();
            unsafe {
                CredReadW(&name(dir), CRED_TYPE_GENERIC, None, &mut p).ok()?;
                let c = &*p;
                let s = (!c.CredentialBlob.is_null()).then(|| String::from_utf8_lossy(std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)).into_owned());
                CredFree(p as *const _);
                s
            }
        }
        pub fn del(dir: &Path) {
            unsafe { CredDeleteW(&name(dir), CRED_TYPE_GENERIC, None) }.ok();
        }
    }
    /// shortcut: sem cofre no Linux, que ainda não é uma plataforma lançada; usar o Secret Service quando for.
    #[cfg(not(windows))]
    mod vault {
        use std::path::Path;
        pub fn put(_: &Path, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("Sem cofre do sistema para guardar o acesso.")
        }
        pub fn get(_: &Path) -> Option<String> {
            None
        }
        pub fn del(_: &Path) {}
    }
    /// Espera a pessoa escolher uma imagem. `None` = desistiu.
    #[cfg(windows)]
    pub fn pick_photo() -> Option<std::io::Result<Vec<u8>>> {
        use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OPENFILENAMEW};
        use windows::core::{PWSTR, w};
        let mut path = [0u16; 4096];
        let mut o = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: window().unwrap_or_default(),
            lpstrFilter: w!("Imagens (JPG, PNG, WebP)\0*.jpg;*.jpeg;*.png;*.webp\0"),
            lpstrFile: PWSTR(path.as_mut_ptr()),
            nMaxFile: path.len() as u32,
            lpstrTitle: w!("Escolha sua foto"),
            Flags: OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        if !unsafe { GetOpenFileNameW(&mut o) }.as_bool() {
            return None;
        }
        let end = path.iter().position(|c| *c == 0).unwrap_or(0);
        Some(read(Path::new(&<std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&path[..end]))))
    }
    #[cfg(not(windows))]
    pub fn pick_photo() -> Option<std::io::Result<Vec<u8>>> {
        let o = std::process::Command::new("zenity").args(["--file-selection", "--file-filter=*.jpg *.jpeg *.png *.webp"]).output().ok()?;
        let p = String::from_utf8(o.stdout).ok()?;
        o.status.success().then(|| read(Path::new(p.trim_end())))
    }
    fn read(p: &Path) -> std::io::Result<Vec<u8>> {
        if std::fs::metadata(p)?.len() > nexus_core::photo::MAX_FILE {
            return Err(std::io::Error::other("Esse arquivo é grande demais."));
        }
        std::fs::read(p)
    }
    #[cfg(windows)]
    fn window() -> Option<windows::Win32::Foundation::HWND> {
        use windows::Win32::Foundation::{HWND, LPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};
        use windows::core::BOOL;
        unsafe extern "system" fn mine(w: HWND, out: LPARAM) -> BOOL {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(w, Some(&mut pid)) };
            let yes = pid == std::process::id() && unsafe { IsWindowVisible(w) }.as_bool();
            if yes {
                unsafe { *(out.0 as *mut Option<HWND>) = Some(w) };
            }
            (!yes).into()
        }
        let mut w = None;
        // Parar no meio conta como erro para o Windows.
        unsafe { EnumWindows(Some(mine), LPARAM(&raw mut w as isize)) }.ok();
        w
    }
    /// Pisca na barra de tarefas até a janela vir para a frente.
    pub fn flash() {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GetForegroundWindow};
            if let Some(hwnd) = window().filter(|w| *w != GetForegroundWindow()) {
                let i = FLASHWINFO { cbSize: size_of::<FLASHWINFO>() as u32, hwnd, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 3, dwTimeout: 0 };
                _ = FlashWindowEx(&i);
            }
        }
    }
    pub fn last_exit(f: Option<nexus_core::diag::Fall>) -> Option<nexus_core::diag::Fall> {
        f
    }
    pub fn call_state(_: &str, _: bool, _: bool) {}
    pub fn to_background() {}
    pub fn on_action(_: impl Fn(super::Action) + Send + 'static) {}
    pub fn install(path: &Path) -> anyhow::Result<()> {
        #[cfg(windows)]
        return nexus_core::update::install(path);
        #[cfg(not(windows))]
        anyhow::bail!("Baixado em {}", path.display())
    }
}

#[cfg(target_os = "android")]
pub mod mobile {
    use super::{Action, MIC_READY};
    use anyhow::{Result, bail, ensure};
    use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JShortArray, JString, JValue};
    use jni::sys::{jboolean, jint, jlong};
    use jni::{JNIEnv, JavaVM};
    use nexus_core::room::Room;
    use nexus_core::sync;
    use nexus_core::video::Packet;
    use nexus_core::voice::system::Feed;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Mutex, OnceLock, mpsc};

    pub const MOBILE: bool = true;

    /// O Skia já compilado usa esta função da libc++, que o NDK estável ainda não traz.
    /// É só o hash das tabelas internas dele (FNV-1a); sem ela o app nem abre.
    #[unsafe(export_name = "_ZNSt6__ndk113__hash_memoryEPKvm")]
    unsafe extern "C" fn hash_memory(p: *const u8, n: usize) -> usize {
        let b = if n == 0 { &[] } else { unsafe { std::slice::from_raw_parts(p, n) } };
        b.iter().fold(0xcbf2_9ce4_8422_2325, |h: usize, x| (h ^ *x as usize).wrapping_mul(0x100_0000_01b3))
    }

    static JAVA: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();
    static LINKS: Mutex<Option<mpsc::Sender<String>>> = Mutex::new(None);
    /// Convite que abriu o app antes do Rust estar pronto.
    static EARLY: Mutex<Option<String>> = Mutex::new(None);
    static ROOM: Mutex<Option<Room>> = Mutex::new(None);
    type OnShare = Box<dyn Fn(Option<(u32, u32, u32)>) + Send>;
    static RATE: Mutex<Option<nexus_core::capture::Rate>> = Mutex::new(None);
    static ON_SHARE: Mutex<Option<OnShare>> = Mutex::new(None);
    type OnAction = Box<dyn Fn(Action) + Send>;
    static ON_ACTION: Mutex<Option<OnAction>> = Mutex::new(None);
    /// Som do celular indo junto com a tela.
    static FEED: Mutex<Option<Feed>> = Mutex::new(None);

    pub fn init(app: &slint::android::AndroidApp) -> mpsc::Receiver<String> {
        // O Android garante que estes ponteiros valem enquanto o app existir.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.unwrap();
        nexus_core::video::set_jvm(app.vm_as_ptr());
        let act = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let global = vm.attach_current_thread().unwrap().new_global_ref(&act).unwrap();
        std::mem::forget(act);
        JAVA.set((vm, global)).ok();
        let (tx, rx) = mpsc::channel();
        if let Some(l) = EARLY.lock().unwrap().take() {
            tx.send(l).ok();
        }
        *LINKS.lock().unwrap() = Some(tx);
        rx
    }

    fn call<R>(f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<R>) -> Option<R> {
        let (vm, act) = JAVA.get()?;
        let mut env = vm.attach_current_thread().ok()?;
        let r = f(&mut env, act.as_obj());
        if env.exception_check().unwrap_or(false) {
            env.exception_describe().ok();
            env.exception_clear().ok();
        }
        r.inspect_err(|e| tracing::warn!("Android: {e}")).ok()
    }
    fn text(method: &str, s: &str) {
        call(|e, a| {
            let s = e.new_string(s)?;
            e.call_method(a, method, "(Ljava/lang/String;)V", &[JValue::Object(&s)])?.v()
        });
    }

    pub fn copy(t: &str) -> bool {
        text("copyText", t);
        true
    }
    pub fn paste() -> String {
        ask("pasteText")
    }
    pub fn send(t: &str) {
        text("sendText", t);
    }
    pub fn install(p: &Path) -> anyhow::Result<()> {
        text("installApk", &p.to_string_lossy());
        Ok(())
    }
    pub fn in_call(on: bool) -> bool {
        call(|e, a| e.call_method(a, "inCall", "(Z)Z", &[JValue::Bool(on as u8)])?.z()).unwrap_or(true)
    }
    static ON_ACCOUNT: Mutex<Option<mpsc::Sender<String>>> = Mutex::new(None);
    pub fn account_ready() -> bool {
        sync::client().is_some() && call(|e, a| e.call_method(a, "hasGoogle", "()Z", &[])?.z()).unwrap_or(false)
    }
    /// A pessoa escolhe uma conta do próprio Android e autoriza. O acesso fica com o sistema.
    pub fn sign_in(_: &Path, stop: &AtomicBool) -> Result<String> {
        let (tx, rx) = mpsc::channel();
        *ON_ACCOUNT.lock().unwrap() = Some(tx);
        call(|e, a| e.call_method(a, "chooseAccount", "()V", &[])?.v());
        let who = loop {
            match rx.recv_timeout(std::time::Duration::from_millis(200)) {
                Ok(w) => break w,
                Err(_) => ensure!(!stop.load(std::sync::atomic::Ordering::Relaxed), "Login cancelado."),
            }
        };
        ensure!(!who.is_empty(), "Login cancelado.");
        token(&who, true)
    }
    pub fn account_access(_: &Path, email: &str) -> Result<String> {
        token(email, false)
    }
    pub fn forget_account(_: &Path) {}
    fn token(who: &str, ask: bool) -> Result<String> {
        let t = call(|e, a| {
            let (w, s) = (e.new_string(who)?, e.new_string(format!("oauth2:{}", sync::SCOPE))?);
            let r = e.call_method(a, "googleToken", "(Ljava/lang/String;Ljava/lang/String;Z)Ljava/lang/String;", &[JValue::Object(&w), JValue::Object(&s), JValue::Bool(ask.into())])?.l()?;
            Ok::<String, jni::errors::Error>(e.get_string(&JString::from(r))?.into())
        });
        match t.as_deref() {
            Some("") if ask => bail!("O login não foi autorizado."),
            Some("") => bail!(sync::SignedOut),
            None | Some("?") => bail!("Não consegui falar com o Google. Confira a internet."),
            Some(t) => Ok(t.to_owned()),
        }
    }
    /// Vazio = desistiu.
    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_account(mut e: JNIEnv, _: JClass, name: JString) {
        let n: String = e.get_string(&name).map(Into::into).unwrap_or_default();
        if let Some(tx) = ON_ACCOUNT.lock().unwrap().take() {
            tx.send(n).ok();
        }
    }
    /// A imagem chega depois, por [`Action::Photo`].
    pub fn pick_photo() -> Option<std::io::Result<Vec<u8>>> {
        call(|e, a| e.call_method(a, "pickPhoto", "()V", &[])?.v());
        None
    }
    pub fn flash() {}
    pub fn to_background() {
        call(|e, a| e.call_method(a, "toBackground", "()V", &[])?.v());
    }
    /// (largura, altura, Hz) da tela do aparelho.
    pub fn display() -> (u32, u32, u32) {
        call(|e, a| {
            let o = e.call_method(a, "display", "()[I", &[])?.l()?;
            let mut v = [0; 3];
            e.get_int_array_region(jni::objects::JIntArray::from(o), 0, &mut v)?;
            Ok((v[0] as u32, v[1] as u32, v[2] as u32))
        })
        .unwrap_or((1080, 2400, 60))
    }
    /// Por onde dá para tocar agora: 0 automático, 1 alto-falante, 2 ouvido, 3 fio, 4 Bluetooth.
    pub fn routes() -> Vec<i32> {
        call(|e, a| {
            let o = jni::objects::JIntArray::from(e.call_method(a, "routes", "()[I", &[])?.l()?);
            let mut v = vec![0; e.get_array_length(&o)? as usize];
            e.get_int_array_region(&o, 0, &mut v)?;
            Ok(v)
        })
        .unwrap_or_default()
    }
    /// Aplica a rota e devolve se o som deve abrir como ligação.
    pub fn use_route(kind: i32) -> bool {
        call(|e, a| e.call_method(a, "useRoute", "(I)Z", &[JValue::Int(kind)])?.z()).unwrap_or(false)
    }
    pub fn export(t: &str) -> std::io::Result<Option<String>> {
        text("sendText", t);
        Ok(None)
    }
    pub fn open_url(url: &str) {
        text("openUrl", url);
    }
    /// Junta o que o Android sabe sobre a última saída. Encerrar em segundo plano é normal e não conta como queda.
    pub fn last_exit(f: Option<nexus_core::diag::Fall>) -> Option<nexus_core::diag::Fall> {
        let why = ask("lastExit");
        if why.is_empty() {
            return f.filter(|f| !f.cause.is_empty());
        }
        let mut f = f.unwrap_or_default();
        f.cause = format!("{}\nAndroid: {why}", f.cause.trim()).trim().to_owned();
        Some(f)
    }
    /// "Samsung SM-S911B · Android 15 (35) · arm64-v8a".
    pub fn device() -> String {
        ask("device")
    }
    fn ask(method: &str) -> String {
        call(|e, a| {
            let o = e.call_method(a, method, "()Ljava/lang/String;", &[])?.l()?;
            let s: String = e.get_string(&JString::from(o))?.into();
            Ok(s)
        })
        .unwrap_or_default()
    }
    pub fn inner_sound() -> bool {
        call(|e, a| e.call_method(a, "innerSound", "()Z", &[])?.z()).unwrap_or(false)
    }
    pub fn call_state(room: &str, muted: bool, deafened: bool) {
        call(|e, a| {
            let r = e.new_string(room)?;
            e.call_method(a, "callState", "(Ljava/lang/String;ZZ)V", &[JValue::Object(&r), JValue::Bool(muted as u8), JValue::Bool(deafened as u8)])?.v()
        });
    }
    pub fn on_action(f: impl Fn(Action) + Send + 'static) {
        *ON_ACTION.lock().unwrap() = Some(Box::new(f));
    }
    /// `sound`: kbps do som do celular, se for junto.
    /// Pede autorização e começa a capturar; `on` recebe o tamanho real ao começar e `None` ao parar.
    pub fn start_share(room: Room, sound: Option<u32>, (w, h, fps): (u32, u32, u32), bitrate: u64, on: impl Fn(Option<(u32, u32, u32)>) + Send + 'static) {
        let r = room.clone();
        *FEED.lock().unwrap() = sound.map(|kbps| Feed::new(kbps, std::sync::Arc::new(move |k, at, d: &[u8]| r.send_audio(k, at, d))));
        *ROOM.lock().unwrap() = Some(room);
        *RATE.lock().unwrap() = Some(nexus_core::capture::Rate::new(bitrate));
        *ON_SHARE.lock().unwrap() = Some(Box::new(on));
        call(|e, a| {
            let v = [w, h, fps, bitrate as u32, sound.is_some() as u32].map(|x| JValue::Int(x as i32));
            e.call_method(a, "startShare", "(IIIII)V", &v)?.v()
        });
    }
    pub fn stop_share() {
        call(|e, a| e.call_method(a, "stopShare", "()V", &[])?.v());
        *ROOM.lock().unwrap() = None;
        *FEED.lock().unwrap() = None;
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_action(_: JNIEnv, _: JClass, what: jint) {
        let x = match what {
            1 => Action::Mute,
            2 => Action::Deafen,
            3 => Action::Leave,
            4 => Action::Phone(true),
            5 => Action::Phone(false),
            _ => return,
        };
        if let Some(f) = &*ON_ACTION.lock().unwrap() {
            f(x);
        }
    }
    /// Vazio = a imagem não abriu.
    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_photo(e: JNIEnv, _: JClass, data: JByteArray) {
        if let (Ok(d), Some(f)) = (e.convert_byte_array(&data), &*ON_ACTION.lock().unwrap()) {
            f(Action::Photo(d));
        }
    }
    /// Som interno: estéreo de 16 bits a 48 kHz.
    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_innerSound(e: JNIEnv, _: JClass, data: JShortArray, n: jint) {
        // Ninguém assistindo: não gasta bateria.
        if ROOM.lock().unwrap().as_ref().is_none_or(|r| r.viewers() == 0) {
            return;
        }
        let mut b = vec![0i16; n.clamp(0, 48_000) as usize];
        if e.get_short_array_region(&data, 0, &mut b).is_ok()
            && let Some(f) = &mut *FEED.lock().unwrap()
        {
            f.push(b.iter().map(|s| *s as f32 / 32768.0));
        }
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_link(mut e: JNIEnv, _: JClass, s: JString) {
        let Ok(s) = e.get_string(&s) else { return };
        let s: String = s.into();
        match &*LINKS.lock().unwrap() {
            Some(tx) => drop(tx.send(s)),
            None => *EARLY.lock().unwrap() = Some(s),
        }
    }
    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_shareStarted(_: JNIEnv, _: JClass, w: jint, h: jint, fps: jint) {
        if let Some(f) = &*ON_SHARE.lock().unwrap() {
            f(Some((w as u32, h as u32, fps as u32)));
        }
    }
    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_shareStopped(_: JNIEnv, _: JClass) {
        if let Some(f) = ON_SHARE.lock().unwrap().take() {
            f(None);
        }
    }
    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_encoded(e: JNIEnv, _: JClass, data: JByteArray, key: jboolean, pts: jlong) {
        let Some(room) = ROOM.lock().unwrap().clone() else { return };
        if let Ok(d) = e.convert_byte_array(&data) {
            room.send_video(Packet { data: d.into(), key: key != 0, pts_us: pts as u64 });
        }
    }
    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_needsKey(_: JNIEnv, _: JClass) -> jboolean {
        ROOM.lock().unwrap().as_ref().is_some_and(|r| r.needs_key()) as jboolean
    }
    /// Taxa inicial (`first`) ou ajuste de cada segundo; 0 = fica como está.
    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_rate(_: JNIEnv, _: JClass, first: jboolean) -> jint {
        let Some(room) = ROOM.lock().unwrap().clone() else { return 0 };
        let mut rate = RATE.lock().unwrap();
        let Some(rate) = rate.as_mut() else { return 0 };
        if first != 0 {
            return if room.relayed() { rate.start_low() as jint } else { 0 };
        }
        rate.tick(room.congestion()).unwrap_or(0) as jint
    }
    /// A pessoa respondeu ao pedido de microfone.
    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_micReady(_: JNIEnv, _: JClass) {
        if let Some(tx) = &*LINKS.lock().unwrap() {
            tx.send(MIC_READY.into()).ok();
        }
    }
    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_eliaxzen_nexus_Native_viewers(_: JNIEnv, _: JClass) -> jint {
        ROOM.lock().unwrap().as_ref().map_or(0, |r| r.viewers() as jint)
    }
}
