//! O que muda de um sistema para o outro.

/// Recado que chega pelo mesmo canal dos convites.
pub const MIC_READY: &str = "!microfone";

#[cfg(not(target_os = "android"))]
pub use desktop::*;
#[cfg(target_os = "android")]
pub use mobile::*;

#[cfg(not(target_os = "android"))]
mod desktop {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::Path;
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
    pub fn install(path: &Path) -> anyhow::Result<()> {
        #[cfg(windows)]
        return nexus_core::update::install(path);
        #[cfg(not(windows))]
        anyhow::bail!("Baixado em {}", path.display())
    }
}

#[cfg(target_os = "android")]
pub mod mobile {
    use super::MIC_READY;
    use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
    use jni::sys::{jboolean, jint, jlong};
    use jni::{JNIEnv, JavaVM};
    use nexus_core::room::Room;
    use nexus_core::video::Packet;
    use std::path::Path;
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
        call(|e, a| {
            let o = e.call_method(a, "pasteText", "()Ljava/lang/String;", &[])?.l()?;
            let s: String = e.get_string(&JString::from(o))?.into();
            Ok(s)
        })
        .unwrap_or_default()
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
    /// Pede autorização e começa a capturar; `on` recebe o tamanho real ao começar e `None` ao parar.
    pub fn start_share(room: Room, (w, h, fps): (u32, u32, u32), bitrate: u64, on: impl Fn(Option<(u32, u32, u32)>) + Send + 'static) {
        *ROOM.lock().unwrap() = Some(room);
        *RATE.lock().unwrap() = Some(nexus_core::capture::Rate::new(bitrate));
        *ON_SHARE.lock().unwrap() = Some(Box::new(on));
        call(|e, a| {
            let v = [w, h, fps, bitrate as u32].map(|x| JValue::Int(x as i32));
            e.call_method(a, "startShare", "(IIII)V", &v)?.v()
        });
    }
    pub fn stop_share() {
        call(|e, a| e.call_method(a, "stopShare", "()V", &[])?.v());
        *ROOM.lock().unwrap() = None;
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
