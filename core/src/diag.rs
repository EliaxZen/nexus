//! Registro em arquivo e relatório de queda, só neste aparelho. Nada sai daqui sem a pessoa mandar.
//!
//! - `nexus.log` guarda o que aconteceu, sem dados pessoais ([`clean`]).
//! - `andamento` existe enquanto o app está aberto e diz qual operação arriscada está em curso. Se ele sobrou
//!   com algo escrito, o app morreu ali, mesmo que ninguém tenha tido chance de anotar o motivo.
//! - `queda.txt` é escrito na hora por um panic ou por uma falha em código nativo (driver, FFmpeg).
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

const MAX: u64 = 1 << 20;
const KEEP: usize = 4;

struct Diag {
    dir: PathBuf,
    log: Mutex<Option<(File, u64)>>,
    now: Mutex<Option<File>>,
    /// Etapas abertas ao mesmo tempo: vídeo e som do PC começam em threads diferentes.
    open: Mutex<Vec<(u32, String)>>,
    system: Mutex<String>,
}
static DIAG: OnceLock<Diag> = OnceLock::new();

/// O que restou da última vez que o app abriu, se ela terminou mal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fall {
    /// Operação em curso quando ele morreu; vazia se nenhuma.
    pub stage: String,
    /// O que o próprio app conseguiu anotar; vazio se foi encerrado de fora.
    pub cause: String,
}

/// Liga o registro. Chame antes de qualquer outra coisa. `dir` é a pasta de dados do app.
pub fn start(dir: &Path) -> Option<Fall> {
    let dir = dir.join("logs");
    fs::create_dir_all(&dir).ok();
    let stage = fs::read_to_string(dir.join("andamento")).unwrap_or_default().trim().to_owned();
    let cause = fs::read_to_string(dir.join("queda.txt")).unwrap_or_default();
    fs::remove_file(dir.join("queda.txt")).ok();
    let now = File::create(dir.join("andamento")).ok();
    DIAG.set(Diag { log: Mutex::new(open(&dir)), now: Mutex::new(now), open: Mutex::default(), system: Mutex::default(), dir }).ok();
    watch();
    (!stage.is_empty() || !cause.is_empty()).then_some(Fall { stage, cause })
}

/// Começo da anotação de queda do processo de transmissão.
pub const FELL: &str = "queda: ";
/// O mesmo aviso de queda, no processo de transmissão ([`crate::sender`]).
pub fn start_child() {
    watch();
}
fn watch() {
    std::panic::set_hook(Box::new(|p| {
        let what = p.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let at = p.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let t = std::thread::current();
        fell(&format!("panic em {at} (thread {}): {what}\n{}", t.name().unwrap_or("?"), native::stack()));
    }));
    native::watch();
}

/// Fechou direito: na próxima vez não há o que perguntar.
pub fn stop() {
    if let Some(d) = DIAG.get() {
        *d.now.lock().unwrap() = None;
        fs::remove_file(d.dir.join("andamento")).ok();
        fs::remove_file(d.dir.join("queda.txt")).ok();
    }
}

/// Versão, sistema, aparelho e placa de vídeo, para o topo do relatório.
pub fn set_system(s: String) {
    tracing::info!("{}", s.replace('\n', " · "));
    if let Some(d) = DIAG.get() {
        *d.system.lock().unwrap() = s;
    }
}

/// Marca uma operação que pode derrubar o app dentro de um driver. Vai para o disco antes de ela começar.
#[must_use]
pub fn risky(what: &str) -> Risky {
    tracing::info!("etapa: {what}");
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Relaxed);
    mark(|v| v.push((n, what.to_owned())));
    Risky(n)
}
pub struct Risky(u32);
impl Drop for Risky {
    fn drop(&mut self) {
        mark(|v| v.retain(|s| s.0 != self.0));
    }
}
fn mark(change: impl FnOnce(&mut Vec<(u32, String)>)) {
    let Some(d) = DIAG.get() else { return };
    let mut open = d.open.lock().unwrap();
    change(&mut open);
    let text = open.iter().map(|s| s.1.as_str()).collect::<Vec<_>>().join(" + ");
    if let Some(f) = &mut *d.now.lock().unwrap() {
        f.set_len(0).and_then(|_| f.rewind()).and_then(|_| f.write_all(text.as_bytes())).ok();
    }
}

/// Pode ser chamado com o processo já condenado: não usa o registro normal nem espera trava.
fn fell(text: &str) {
    let Some(d) = DIAG.get() else {
        // Processo de transmissão: quem anota é o app, que lê isto.
        return drop(writeln!(io::stderr(), "{FELL}{}", clean(text)));
    };
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(d.dir.join("queda.txt")) {
        writeln!(f, "{}", clean(text)).ok();
    }
}

fn open(dir: &Path) -> Option<(File, u64)> {
    let f = OpenOptions::new().create(true).append(true).open(dir.join("nexus.log")).ok()?;
    let n = f.metadata().map_or(0, |m| m.len());
    Some((f, n))
}
fn old(dir: &Path, k: usize) -> PathBuf {
    dir.join(if k == 0 { "nexus.log".into() } else { format!("nexus.{k}.log") })
}

/// Destino do `tracing`: um evento por vez, já limpo.
pub struct Writer;
impl Write for Writer {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if let Some(d) = DIAG.get()
            && let Ok(mut log) = d.log.lock()
        {
            let line = clean(&String::from_utf8_lossy(b));
            if log.as_ref().is_some_and(|l| l.1 > MAX) {
                *log = None;
                (0..KEEP - 1).rev().for_each(|k| drop(fs::rename(old(&d.dir, k), old(&d.dir, k + 1))));
                *log = open(&d.dir);
            }
            if let Some((f, n)) = &mut *log {
                f.write_all(line.as_bytes())?;
                *n += line.len() as u64;
            }
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// As últimas linhas do registro.
pub fn tail(lines: usize) -> String {
    let Some(d) = DIAG.get() else { return String::new() };
    let mut s = String::new();
    for k in (0..KEEP).rev() {
        s += &fs::read(old(&d.dir, k)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    }
    let v: Vec<&str> = s.lines().collect();
    v[v.len().saturating_sub(lines)..].join("\n")
}

/// Texto que a pessoa lê, copia ou manda. É sempre isto, inteiro, que ela vê antes.
pub fn report(fall: Option<&Fall>, lines: usize) -> String {
    let system = DIAG.get().map(|d| d.system.lock().unwrap().clone()).unwrap_or_default();
    let mut s = format!("NEXUS {}\n{system}\n", crate::VERSION);
    if let Some(f) = fall {
        s += &format!("\nEtapa em curso: {}\n", if f.stage.is_empty() { "nenhuma" } else { &f.stage });
        s += &format!("O que o app anotou: {}\n", if f.cause.is_empty() { "nada; pode ter sido encerrado por outro programa" } else { f.cause.trim() });
    }
    s + "\nRegistro:\n" + &tail(lines)
}

pub fn erase() {
    let Some(d) = DIAG.get() else { return };
    let mut log = d.log.lock().unwrap();
    *log = None;
    (0..KEEP).for_each(|k| drop(fs::remove_file(old(&d.dir, k))));
    *log = open(&d.dir);
}

/// Texto dentro de um endereço da web.
pub fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Página do GitHub já preenchida; a pessoa revisa e decide se publica. Relatório longo é cortado
/// porque o endereço tem limite.
pub fn issue_link(report: &str) -> String {
    let mut body = String::from("**O que você estava fazendo?**\n\n\n**Relatório**\n```\n");
    // Fica o começo (sistema e causa) e o fim (últimas linhas).
    let c: Vec<char> = report.chars().collect();
    if c.len() > 3600 {
        body.extend(&c[..1800]);
        body += "\n[…]\n";
        body.extend(&c[c.len() - 1800..]);
    } else {
        body += report;
    }
    body += "\n```\n";
    format!("https://github.com/EliaxZen/nexus/issues/new?title={}&body={}", enc("O NEXUS fechou sozinho"), enc(&body))
}

/// Tira o que identifica alguém ou abre uma sala: convites, chaves, tokens, e-mails, IPs e a pasta do usuário.
pub fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut word = String::new();
    let part = |c: char| c.is_alphanumeric() || "._-+@:%=/\\#?&~[]".contains(c);
    for c in s.chars() {
        if part(c) {
            word.push(c);
        } else {
            out += &clean_word(&word);
            word.clear();
            out.push(c);
        }
    }
    out + &clean_word(&word)
}

fn clean_word(w: &str) -> String {
    // C:\Users\Nome\… e /home/nome/…, também dentro de um caminho maior.
    for base in ["\\Users\\", "/Users/", "/home/"] {
        if let Some(i) = w.to_ascii_lowercase().find(&base.to_ascii_lowercase()) {
            let rest = &w[i + base.len()..];
            let end = rest.find(['\\', '/']).unwrap_or(rest.len());
            return format!("{}[usuário]{}", &w[..i + base.len()], clean_word(&rest[end..]));
        }
    }
    if w.contains('@') && w.contains('.') {
        return "[e-mail]".into();
    }
    if is_ip(w) {
        return "[ip]".into();
    }
    let mut out = String::new();
    let mut piece = String::new();
    for c in w.chars().chain(['\0']) {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            piece.push(c);
            continue;
        }
        out += if is_secret(&piece) { "[oculto]" } else { &piece };
        piece.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

fn is_ip(w: &str) -> bool {
    let w = w.trim_matches(['.', ',', '=']);
    let w = w.rsplit('=').next().unwrap_or(w);
    let host = w.trim_start_matches('[').split(']').next().unwrap_or("");
    host.parse::<std::net::IpAddr>().is_ok_and(|_| host.len() > 3) || w.parse::<std::net::SocketAddr>().is_ok()
}

/// Convite, identidade de aparelho (mesmo abreviada) ou token.
fn is_secret(p: &str) -> bool {
    let digits = p.chars().any(|c| c.is_ascii_digit());
    let letters = p.chars().any(|c| c.is_ascii_alphabetic());
    let hex = p.len() >= 10 && p.chars().all(|c| c.is_ascii_hexdigit()) && !p.starts_with("0x") && !p.starts_with("0X");
    let code = p.len() > 20 && p[..2].eq_ignore_ascii_case("NX") && !p.contains(['_', '-']);
    (hex && digits && letters) || code || (p.len() >= 32 && digits && letters && !p.contains("nexus"))
}

/// Falhas em C, driver ou FFmpeg, que o Rust não vê.
#[cfg(not(windows))]
mod native {
    use crash_handler::{CrashContext, CrashEventResult, CrashHandler, make_crash_event};
    pub fn stack() -> String {
        std::backtrace::Backtrace::force_capture().to_string()
    }
    pub fn watch() {
        let f = |c: &CrashContext| {
            #[cfg(target_arch = "x86_64")]
            let pc = c.context.uc_mcontext.gregs[libc::REG_RIP as usize] as usize;
            #[cfg(target_arch = "aarch64")]
            let pc = c.context.uc_mcontext.pc as usize;
            let mut i: libc::Dl_info = unsafe { std::mem::zeroed() };
            let place = if unsafe { libc::dladdr(pc as _, &mut i) } != 0 && !i.dli_fname.is_null() {
                let name = unsafe { std::ffi::CStr::from_ptr(i.dli_fname) }.to_string_lossy().into_owned();
                format!("{} + {:#x}", name.rsplit('/').next().unwrap_or(""), pc.wrapping_sub(i.dli_fbase as usize))
            } else {
                format!("{pc:#x}")
            };
            super::fell(&format!("falha nativa: sinal {} em {place}", c.siginfo.ssi_signo));
            // Deixa o sistema seguir com o dele (no Android, a página de queda e o histórico).
            CrashEventResult::Handled(false)
        };
        match CrashHandler::attach(unsafe { make_crash_event(f) }) {
            // Vale até o processo acabar.
            Ok(h) => std::mem::forget(h),
            Err(e) => tracing::warn!("sem aviso de falha nativa: {e}"),
        }
    }
}

/// O pacote `crash-handler` não liga no mingw (falta `_invoke_watson`); o filtro do próprio Windows basta.
#[cfg(windows)]
mod native {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    use windows::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, EXCEPTION_ILLEGAL_INSTRUCTION, EXCEPTION_INT_DIVIDE_BY_ZERO, EXCEPTION_PRIV_INSTRUCTION, HMODULE};
    use windows::Win32::System::Diagnostics::Debug::{AddVectoredExceptionHandler, EXCEPTION_POINTERS, RtlCaptureStackBackTrace, SetUnhandledExceptionFilter};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::System::LibraryLoader::*;
    use windows::core::PCWSTR;

    fn place(at: usize) -> String {
        let mut m = HMODULE::default();
        let mut b = [0u16; 260];
        let n = unsafe {
            if GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, PCWSTR(at as _), &mut m).is_err() {
                return format!("{at:#x}");
            }
            GetModuleFileNameW(Some(m), &mut b)
        };
        let name = String::from_utf16_lossy(&b[..n as usize]);
        format!("{} + {:#x}", name.rsplit('\\').next().unwrap_or(""), at.wrapping_sub(m.0 as usize))
    }
    /// O executável vai sem símbolos; módulo e posição bastam para achar a linha depois.
    pub fn stack() -> String {
        let mut f = [std::ptr::null_mut(); 40];
        let n = unsafe { RtlCaptureStackBackTrace(0, &mut f, None) };
        f[..n as usize].iter().map(|p| format!("\n  {}", place(*p as usize))).collect()
    }
    unsafe fn note(p: *const EXCEPTION_POINTERS) {
        static ONCE: AtomicBool = AtomicBool::new(false);
        if !ONCE.swap(true, Relaxed)
            && let Some(r) = unsafe { p.as_ref().and_then(|p| p.ExceptionRecord.as_ref()) }
        {
            super::fell(&format!("falha nativa: {:#x} em {}{}", r.ExceptionCode.0, place(r.ExceptionAddress as usize), stack()));
        }
    }
    unsafe extern "system" fn filter(p: *const EXCEPTION_POINTERS) -> i32 {
        unsafe { note(p) };
        0 // EXCEPTION_CONTINUE_SEARCH: o Visualizador de Eventos também registra
    }
    /// Na thread principal, o mingw encerra o processo antes de o filtro acima ser chamado. Este vê a falha
    /// primeiro, mas também as que alguém trata; se o app seguir e fechar direito, a anotação é apagada.
    unsafe extern "system" fn early(p: *mut EXCEPTION_POINTERS) -> i32 {
        let fatal = [EXCEPTION_ACCESS_VIOLATION, EXCEPTION_ILLEGAL_INSTRUCTION, EXCEPTION_INT_DIVIDE_BY_ZERO, EXCEPTION_PRIV_INSTRUCTION];
        unsafe {
            if GetCurrentThreadId() == MAIN.load(Relaxed) && p.as_ref().and_then(|p| p.ExceptionRecord.as_ref()).is_some_and(|r| fatal.contains(&r.ExceptionCode)) {
                note(p);
            }
        }
        0
    }
    static MAIN: AtomicU32 = AtomicU32::new(0);
    /// `abort()` chamado dentro de C não passa pelo filtro acima.
    extern "C" fn aborted(_: i32) {
        super::fell(&format!("abort em código nativo{}", stack()));
    }
    unsafe extern "C" {
        fn signal(sig: i32, f: extern "C" fn(i32)) -> usize;
    }
    pub fn watch() {
        unsafe {
            MAIN.store(GetCurrentThreadId(), Relaxed);
            AddVectoredExceptionHandler(0, Some(early));
            SetUnhandledExceptionFilter(Some(filter));
            signal(22, aborted); // SIGABRT
        }
    }
}

pub(crate) fn segfault() {
    unsafe { std::ptr::dangling_mut::<u32>().wrapping_byte_add(64).write_volatile(1) }
}

/// Derruba o app de propósito, para testar o relatório. `NEXUS_QUEDA=panic|nativa|thread|fora`; com
/// `abrir:CODIFICADOR` ou `quadro:CODIFICADOR`, só o processo de transmissão ([`crate::sender`]).
pub fn fall_on_purpose() {
    match std::env::var("NEXUS_QUEDA").as_deref() {
        Ok("panic") => panic!("queda de teste"),
        Ok("nativa") => {
            let _s = risky("queda de teste");
            segfault()
        }
        Ok("thread") => drop(std::thread::spawn(segfault).join()),
        Ok("fora") => {
            std::mem::forget(risky("queda de teste"));
            std::process::exit(9)
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nada_pessoal_chega_ao_registro() {
        let id = iroh::SecretKey::from_bytes(&[5; 32]).public();
        let invite = crate::invite::Invite { room: [9; 16], hosts: vec![id] };
        for secret in [
            invite.link(),
            invite.code(),
            format!("nexus://{}", invite.code().to_lowercase()),
            id.to_string(),
            id.fmt_short().to_string(),
            "192.168.0.15".into(),
            "177.32.10.4:51820".into(),
            "[2804:14c:65::1]:443".into(),
            "fe80::1c2b:3d4e".into(),
            "fulano@gmail.com".into(),
            "eyJhbGciOiJSUzI1NiIsImtpZCI6IjEyMzQ1Njc4OTAifQ".into(),
            r"C:\Users\Maria\AppData\nexus.json".into(),
            "/home/maria/nexus".into(),
        ] {
            for text in [secret.clone(), format!("erro: ({secret}) falhou"), format!("addr={secret}, x")] {
                let c = clean(&text);
                assert!(c.contains('['), "{text} -> {c}");
                for bad in [invite.code().as_str(), &id.to_string(), &id.fmt_short().to_string(), "192.168", "177.32", "2804", "1c2b", "fulano", "eyJ", "Maria", "maria"] {
                    assert!(!c.to_lowercase().contains(&bad.to_lowercase()), "{text} -> {c}");
                }
            }
        }
    }
    #[test]
    fn o_que_ajuda_a_resolver_continua_legivel() {
        for s in [
            "h264_nvenc indisponível: filtro de captura: Function not implemented",
            "2026-12-23T04:16:38.012638Z  INFO nexus_core::capture: transmitindo 3840x2160 a 144 FPS com hevc_nvenc",
            "falha nativa: 0xc0000005 em nvEncodeAPI64.dll + 0x1a2b3c",
            "NVIDIA GeForce RTX 4070 · driver 32.0.15.6094 · Windows 11 26100",
            "panic em core/src/voice/mixer.rs:210 (thread nexus-mixer): index out of bounds",
        ] {
            assert_eq!(clean(s), s);
        }
    }
    #[test]
    fn registro_gira_e_a_queda_aparece_na_volta() {
        let d = std::env::temp_dir().join(format!("nexus-diag-{}", rand::random::<u64>()));
        assert_eq!(start(&d), None);
        let _s = risky("abrindo h264_nvenc");
        drop(risky("abrindo o som do PC"));
        fell("falha nativa: 0xc0000005");
        // Outra abertura do app lê o que ficou.
        let logs = d.join("logs");
        assert_eq!(fs::read_to_string(logs.join("andamento")).unwrap(), "abrindo h264_nvenc");
        assert!(fs::read_to_string(logs.join("queda.txt")).unwrap().contains("0xc0000005"));
        let line = "x".repeat(1000) + "\n";
        for _ in 0..6000 {
            Writer.write_all(line.as_bytes()).unwrap();
        }
        let total: u64 = fs::read_dir(&logs).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).sum();
        assert!(total < 5 * MAX, "{total}");
        assert_eq!(tail(3).lines().count(), 3);
        let r = report(Some(&Fall { stage: "abrindo h264_nvenc".into(), cause: String::new() }), 5000);
        assert!(r.contains("abrindo h264_nvenc") && r.contains("outro programa"));
        assert!(issue_link(&r).len() < 8000, "{}", issue_link(&r).len());
        erase();
        assert_eq!(tail(10), "");
        drop(std::panic::take_hook());
        fs::remove_dir_all(d).ok();
    }
}
