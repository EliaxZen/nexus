//! Conta Google, opcional: guarda perfil e preferências na pasta do app no Drive da própria pessoa.
//! Sem servidor nosso. A chave do aparelho e o volume dado a cada pessoa nunca sobem.
use crate::proto::Card;
use crate::share::Quality;
use crate::store::{Recent, Sound, Store};
use crate::voice::Speak;
use crate::{photo, proto::Profile};
use anyhow::{Context, Result, bail, ensure};
use data_encoding::{BASE64, BASE64URL_NOPAD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use ureq::http::Response;

/// Só a pasta oculta do próprio app; o resto do Drive fica fora de alcance.
pub const SCOPE: &str = "https://www.googleapis.com/auth/drive.appdata";
const PREFS: &str = "perfil.json";
const ROOMS: &str = "salas.json";
const VERSION: u32 = 1;
const MAX_FILE: u64 = 512 << 10;

/// O app no Google Cloud. Vem de fora na hora de compilar; sem isso, o login nem aparece.
/// Num app instalado o `secret` não é segredo de verdade: o que protege é o PKCE.
#[derive(Clone, Copy)]
pub struct Client {
    pub id: &'static str,
    pub secret: &'static str,
}
pub fn client() -> Option<Client> {
    let id = option_env!("NEXUS_GOOGLE_ID").unwrap_or("");
    (!id.is_empty()).then_some(Client { id, secret: option_env!("NEXUS_GOOGLE_SECRET").unwrap_or("") })
}

/// O Google não aceita mais este login; a pessoa precisa entrar de novo.
#[derive(Debug)]
pub struct SignedOut;
impl std::fmt::Display for SignedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("O Google pediu para você entrar de novo na conta.")
    }
}
impl std::error::Error for SignedOut {}

fn agent() -> ureq::Agent {
    let t = |s| Some(Duration::from_secs(s));
    ureq::Agent::config_builder().http_status_as_error(false).timeout_connect(t(10)).timeout_global(t(60)).build().into()
}
fn body(mut r: Response<ureq::Body>) -> Result<Vec<u8>> {
    let code = r.status().as_u16();
    if code == 401 {
        bail!(SignedOut);
    }
    ensure!(r.status().is_success(), "O Google respondeu com o erro {code}. Tente mais tarde.");
    Ok(r.body_mut().with_config().limit(MAX_FILE).read_to_vec()?)
}
const OFFLINE: &str = "Não consegui falar com o Google. Confira a internet.";

// ---- login no PC

pub struct Ends {
    auth: String,
    token: String,
    drive: String,
    upload: String,
}
impl Default for Ends {
    fn default() -> Self {
        // Só nas compilações de desenvolvimento, para testar sem conta. O app lançado ignora.
        #[cfg(debug_assertions)]
        if let Ok(b) = std::env::var("NEXUS_GOOGLE_TEST") {
            return Self { auth: format!("{b}/auth"), token: format!("{b}/token"), drive: format!("{b}/drive"), upload: format!("{b}/upload") };
        }
        Self {
            auth: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            drive: "https://www.googleapis.com/drive/v3".into(),
            upload: "https://www.googleapis.com/upload/drive/v3".into(),
        }
    }
}

pub struct Tokens {
    pub access: String,
    /// Vai para o cofre do sistema.
    pub refresh: String,
}

/// Espera a volta do navegador em `127.0.0.1`.
pub struct Login {
    listener: TcpListener,
    back: String,
    verifier: String,
    state: String,
}
fn secret() -> String {
    BASE64URL_NOPAD.encode(&rand::random::<[u8; 32]>())
}
impl Login {
    /// O segundo valor é o endereço para abrir no navegador.
    pub fn begin(e: &Ends, c: Client) -> Result<(Self, String)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let back = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        let (verifier, state) = (secret(), secret());
        let hash = BASE64URL_NOPAD.encode(&Sha256::digest(&verifier));
        let q = [
            ("client_id", c.id),
            ("redirect_uri", &back),
            ("response_type", "code"),
            ("scope", SCOPE),
            ("code_challenge", &hash),
            ("code_challenge_method", "S256"),
            ("state", &state),
        ];
        let url = format!("{}?{}", e.auth, q.map(|(k, v)| format!("{k}={}", crate::diag::enc(v))).join("&"));
        Ok((Self { listener, back, verifier, state }, url))
    }
    pub fn finish(self, e: &Ends, c: Client, cancel: &AtomicBool) -> Result<Tokens> {
        let end = Instant::now() + Duration::from_secs(300);
        let code = loop {
            ensure!(!cancel.load(Relaxed), "Login cancelado.");
            ensure!(Instant::now() < end, "O login demorou demais. Tente de novo.");
            match self.listener.accept() {
                // O navegador também pede ícones, e qualquer programa pode bater aqui: só vale quem traz o nosso `state`.
                Ok((s, _)) => match self.answer(s) {
                    Some(Ok(code)) => break code,
                    Some(Err(e)) => return Err(e),
                    None => {}
                },
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        };
        let t = ask(e, c, &[("grant_type", "authorization_code"), ("code", &code), ("code_verifier", &self.verifier), ("redirect_uri", &self.back)])?;
        // A pessoa pode desmarcar a permissão na tela do Google.
        ensure!(t.scope.split(' ').any(|s| s == SCOPE), "Sem a permissão da pasta do app não dá para sincronizar. Entre de novo e deixe a caixa marcada.");
        ensure!(!t.refresh_token.is_empty(), "O Google não devolveu o acesso. Tente de novo.");
        Ok(Tokens { access: t.access_token, refresh: t.refresh_token })
    }
    fn answer(&self, mut s: TcpStream) -> Option<Result<String>> {
        s.set_nonblocking(false).ok()?;
        s.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
        s.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
        let (mut b, end) = (vec![], Instant::now() + Duration::from_secs(3));
        while !b.windows(4).any(|w| w == b"\r\n\r\n") {
            let mut x = [0; 1024];
            match s.read(&mut x) {
                Ok(n) if n > 0 && b.len() < 16 << 10 && Instant::now() < end => b.extend(&x[..n]),
                _ => return None,
            }
        }
        let head = String::from_utf8_lossy(&b);
        let q = head.lines().next()?.strip_prefix("GET /?")?.split(' ').next()?.to_owned();
        let get = |k: &str| q.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).map(unescape);
        if get("state").as_deref() != Some(self.state.as_str()) {
            s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok();
            return None;
        }
        let r = match (get("code"), get("error")) {
            (Some(c), None) if !c.is_empty() => Ok(c),
            _ => Err(anyhow::anyhow!("O login não foi autorizado.")),
        };
        let say = if r.is_ok() { "Tudo certo. Pode fechar esta página e voltar ao NEXUS." } else { "Login cancelado. Pode fechar esta página e voltar ao NEXUS." };
        let page = format!("<!doctype html><meta charset=utf-8><title>NEXUS</title><body style='font:18px system-ui;padding:3em'>{say}");
        write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}", page.len()).ok();
        Some(r)
    }
}
fn unescape(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Answer {
    access_token: String,
    refresh_token: String,
    scope: String,
    error: String,
}
fn ask(e: &Ends, c: Client, form: &[(&str, &str)]) -> Result<Answer> {
    let mut f = form.to_vec();
    f.push(("client_id", c.id));
    if !c.secret.is_empty() {
        f.push(("client_secret", c.secret));
    }
    let mut r = agent().post(&e.token).send_form(f).context(OFFLINE)?;
    let code = r.status().as_u16();
    let a: Answer = serde_json::from_slice(&r.body_mut().with_config().limit(64 << 10).read_to_vec()?).unwrap_or_default();
    if a.error == "invalid_grant" {
        bail!(SignedOut);
    }
    // O nome do erro é um código fixo do Google; nada do pedido aparece aqui.
    ensure!(code == 200 && !a.access_token.is_empty(), "O Google recusou o login (erro {code}).");
    Ok(a)
}
/// Troca o que está no cofre por um acesso de uma hora.
pub fn renew(e: &Ends, c: Client, refresh: &str) -> Result<String> {
    Ok(ask(e, c, &[("grant_type", "refresh_token"), ("refresh_token", refresh)])?.access_token)
}

// ---- pasta do app no Drive

#[derive(Deserialize)]
struct File {
    id: String,
    name: String,
}
pub struct Drive {
    e: Ends,
    http: ureq::Agent,
    auth: String,
}
impl Drive {
    pub fn new(e: Ends, access: &str) -> Self {
        Self { e, http: agent(), auth: format!("Bearer {access}") }
    }
    /// Só para mostrar na tela de quem é a conta.
    pub fn email(&self) -> Result<String> {
        #[derive(Deserialize)]
        struct About {
            user: User,
        }
        #[derive(Deserialize)]
        struct User {
            #[serde(rename = "emailAddress", default)]
            email: String,
        }
        let r = self.http.get(format!("{}/about", self.e.drive)).query("fields", "user(emailAddress)").header("Authorization", &self.auth).call().context(OFFLINE)?;
        let a: About = serde_json::from_slice(&body(r)?)?;
        Ok(a.user.email.chars().filter(|c| !c.is_control()).take(120).collect())
    }
    /// Do mais novo para o mais velho.
    fn list(&self) -> Result<Vec<File>> {
        #[derive(Deserialize)]
        struct Page {
            files: Vec<File>,
        }
        let r = self.http.get(format!("{}/files", self.e.drive)).query("spaces", "appDataFolder").query("orderBy", "modifiedTime desc").query("pageSize", "100").query("fields", "files(id,name)");
        let p: Page = serde_json::from_slice(&body(r.header("Authorization", &self.auth).call().context(OFFLINE)?)?)?;
        // O `id` entra no endereço dos próximos pedidos.
        Ok(p.files.into_iter().filter(|f| !f.id.is_empty() && f.id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))).collect())
    }
    fn get<T: DeserializeOwned>(&self, id: &str) -> Result<T> {
        #[derive(Deserialize)]
        struct Head {
            v: u32,
        }
        let r = self.http.get(format!("{}/files/{id}", self.e.drive)).query("alt", "media").header("Authorization", &self.auth).call().context(OFFLINE)?;
        let b = body(r)?;
        const BAD: &str = "Não entendi os dados guardados na sua conta.";
        let h: Head = serde_json::from_slice(&b).context(BAD)?;
        ensure!(h.v <= VERSION, "Sua conta tem dados de um NEXUS mais novo. Atualize este aparelho.");
        serde_json::from_slice(&b).context(BAD)
    }
    fn put<T: Serialize>(&self, files: &[File], name: &str, v: &T) -> Result<()> {
        let data = serde_json::to_vec(v)?;
        ensure!(data.len() as u64 <= MAX_FILE, "Dados demais para sincronizar.");
        let mut same = files.iter().filter(|f| f.name == name);
        if let Some(f) = same.next() {
            let r = self.http.patch(format!("{}/files/{}", self.e.upload, f.id)).query("uploadType", "media").header("Authorization", &self.auth).content_type("application/json");
            body(r.send(&data[..]).context(OFFLINE)?)?;
            // O Drive aceita nomes repetidos: dois aparelhos novos ao mesmo tempo criam dois.
            for f in same {
                self.delete(&f.id)?;
            }
            return Ok(());
        }
        let edge = secret();
        let meta = serde_json::json!({ "name": name, "parents": ["appDataFolder"] });
        let mut b = format!("--{edge}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{edge}\r\nContent-Type: application/json\r\n\r\n").into_bytes();
        b.extend(&data);
        b.extend(format!("\r\n--{edge}--\r\n").as_bytes());
        let r = self.http.post(format!("{}/files", self.e.upload)).query("uploadType", "multipart").header("Authorization", &self.auth).content_type(format!("multipart/related; boundary={edge}"));
        body(r.send(&b[..]).context(OFFLINE)?)?;
        Ok(())
    }
    fn delete(&self, id: &str) -> Result<()> {
        let r = self.http.delete(format!("{}/files/{id}", self.e.drive)).header("Authorization", &self.auth).call().context(OFFLINE)?;
        // Já não existir é o que se queria.
        if r.status().as_u16() != 404 {
            body(r)?;
        }
        Ok(())
    }
    /// Apaga tudo o que o NEXUS guardou na conta.
    pub fn wipe(&self) -> Result<()> {
        loop {
            let v = self.list()?;
            if v.is_empty() {
                return Ok(());
            }
            for f in v {
                self.delete(&f.id)?;
            }
        }
    }
    pub fn wipe_rooms(&self) -> Result<()> {
        self.list()?.iter().filter(|f| f.name == ROOMS).try_for_each(|f| self.delete(&f.id))
    }
}

// ---- o que sobe, campo por campo

/// Lista fechada: campo novo em [`crate::store::Data`] não sobe sem alguém decidir aqui.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Prefs {
    v: u32,
    profile: Profile,
    status: String,
    photo: String,
    light: bool,
    still: bool,
    chat_alerts: bool,
    sound: Sound,
    quality: Quality,
}
impl Prefs {
    fn of(st: &Store) -> Option<Self> {
        let d = &st.data;
        let mut sound = d.sound.clone();
        local_sound(&mut sound, 0, Speak::default());
        Some(Self {
            v: VERSION,
            profile: d.profile.clone()?,
            status: d.status.clone(),
            photo: BASE64.encode(&st.photo()),
            light: d.light,
            still: d.still,
            chat_alerts: d.chat_alerts,
            sound,
            quality: d.quality,
        })
    }
    /// A conta pode ter sido mexida por outro programa.
    fn clean(mut self) -> Self {
        let c = Card { profile: self.profile, status: self.status, photo: 0 }.clean();
        (self.profile, self.status) = (c.profile, c.status);
        if BASE64.decode(self.photo.as_bytes()).ok().and_then(|b| photo::round(&b)).is_none() {
            self.photo.clear();
        }
        let s = &mut self.sound;
        local_sound(s, 0, Speak::default());
        for v in [&mut s.listen.volume, &mut s.chime_volume, &mut s.reaction_volume] {
            *v = v.clamp(0.0, 2.0);
        }
        s.listen.duck = s.listen.duck.min(3);
        self.quality.fps = self.quality.fps.min(1000);
        self.quality.mbps = self.quality.mbps.clamp(1, 300);
        self
    }
    fn put(self, st: &mut Store) -> Result<()> {
        st.set_photo(&BASE64.decode(self.photo.as_bytes()).unwrap_or_default())?;
        let d = &mut st.data;
        let (route, speak) = (d.sound.route, d.sound.speak);
        d.profile = Some(self.profile);
        d.status = self.status;
        (d.light, d.still, d.chat_alerts) = (self.light, self.still, self.chat_alerts);
        d.sound = self.sound;
        local_sound(&mut d.sound, route, speak);
        d.quality = self.quality;
        Ok(())
    }
}

/// O microfone e a saída são de cada aparelho: sem cancelar o eco, o que serve no fone do PC incomoda a sala no alto-falante do celular.
fn local_sound(s: &mut Sound, route: i32, speak: Speak) {
    s.route = route;
    s.speak = speak;
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Rooms {
    v: u32,
    list: Vec<Recent>,
}
impl Rooms {
    fn of(st: &Store) -> Self {
        Self { v: VERSION, list: st.data.recent.clone() }
    }
    fn clean(mut self) -> Self {
        self.list.truncate(20);
        for r in &mut self.list {
            r.name = r.name.chars().filter(|c| !c.is_control()).take(60).collect();
            r.hosts.truncate(6);
        }
        self
    }
    /// As salas dos dois, da mais recente para a mais antiga.
    fn join(mut self, o: Self) -> Self {
        self.list.extend(o.list);
        self.list.sort_by_key(|r| std::cmp::Reverse(r.when));
        let mut seen = std::collections::HashSet::new();
        self.list.retain(|r| seen.insert(r.room));
        self.list.truncate(20);
        self
    }
}

fn hash(v: &impl Serialize) -> String {
    BASE64URL_NOPAD.encode(&Sha256::digest(serde_json::to_vec(v).unwrap_or_default()))
}

/// O que fazer, comparando com a última vez em que os dois lados ficaram iguais.
#[derive(Debug, PartialEq)]
enum Step {
    Same,
    Send,
    Take,
    /// Os dois mudaram, ou é a primeira vez.
    Both,
    /// Estava lá e foi apagado por outro aparelho.
    Gone,
}
fn step(base: &str, here: &str, there: Option<&str>) -> Step {
    match there {
        None if base.is_empty() => Step::Send,
        None => Step::Gone,
        Some(t) if t == here => Step::Same,
        Some(t) if t == base => Step::Send,
        Some(_) if here == base => Step::Take,
        Some(_) => Step::Both,
    }
}

/// Neste aparelho, sobre a conta. O acesso em si fica no cofre do sistema.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub on: bool,
    pub email: String,
    /// Guardar também as salas recentes: cada uma é uma chave.
    pub rooms: bool,
    prefs_base: String,
    rooms_base: String,
}
impl Account {
    pub fn set_rooms(&mut self, on: bool) {
        self.rooms = on;
        self.rooms_base.clear();
    }
}

/// Falta enviar alguma coisa? Não usa a rede.
pub fn pending(st: &Store) -> bool {
    let a = &st.data.account;
    a.on && (Prefs::of(st).is_some_and(|p| hash(&p) != a.prefs_base) || a.rooms && (!st.data.keep_recent || hash(&Rooms::of(st)) != a.rooms_base))
}

#[derive(Debug, Default, PartialEq)]
pub struct Done {
    /// As preferências daqui mudaram.
    pub prefs: bool,
    pub rooms: bool,
    /// Outro aparelho apagou os dados da conta.
    pub gone: bool,
}

const MOVED: &str = "As preferências mudaram durante a sincronização. Tento de novo já já.";

pub fn run(d: &Drive, store: &Mutex<Store>) -> Result<Done> {
    let files = d.list()?;
    let find = |n: &str| files.iter().find(|f| f.name == n);
    let mut done = Done::default();

    let (mine, base) = {
        let st = store.lock().unwrap();
        (Prefs::of(&st).context("Preencha seu nome primeiro.")?, st.data.account.prefs_base.clone())
    };
    let theirs = find(PREFS).map(|f| d.get::<Prefs>(&f.id)).transpose()?.map(Prefs::clean);
    let here = hash(&mine);
    let mut now = here.clone();
    match step(&base, &here, theirs.as_ref().map(hash).as_deref()) {
        Step::Same => {}
        Step::Gone => return Ok(Done { gone: true, ..done }),
        s @ (Step::Send | Step::Both) if s == Step::Send || !base.is_empty() => d.put(&files, PREFS, &mine)?,
        // Primeira vez neste aparelho: o que já estava na conta vale.
        _ => {
            let mut st = store.lock().unwrap();
            ensure!(Prefs::of(&st).as_ref() == Some(&mine), MOVED);
            theirs.context(MOVED)?.put(&mut st)?;
            now = Prefs::of(&st).as_ref().map(hash).unwrap_or_default();
            done.prefs = true;
        }
    }
    let mut st = store.lock().unwrap();
    st.data.account.prefs_base = now;
    st.save();
    if !st.data.account.rooms {
        return Ok(done);
    }
    if !st.data.keep_recent {
        // Quem não guarda salas aqui também não as deixa na conta, e a lista vazia daqui não apaga a dos outros aparelhos.
        drop(st);
        files.iter().filter(|f| f.name == ROOMS).try_for_each(|f| d.delete(&f.id))?;
        let mut st = store.lock().unwrap();
        st.data.account.set_rooms(false);
        st.save();
        return Ok(Done { rooms: true, ..done });
    }

    let (mine, base) = (Rooms::of(&st), st.data.account.rooms_base.clone());
    drop(st);
    let theirs = find(ROOMS).map(|f| d.get::<Rooms>(&f.id)).transpose()?.map(Rooms::clean);
    let here = hash(&mine);
    let there = theirs.as_ref().map(hash);
    let new = match (step(&base, &here, there.as_deref()), theirs) {
        (Step::Take, Some(t)) => t,
        (Step::Both, Some(t)) => mine.join(t),
        (Step::Gone, _) => {
            let mut st = store.lock().unwrap();
            st.data.account.set_rooms(false);
            st.save();
            return Ok(Done { rooms: true, ..done });
        }
        _ => mine,
    };
    let now = hash(&new);
    if Some(&now) != there.as_ref() {
        d.put(&files, ROOMS, &new)?;
    }
    let mut st = store.lock().unwrap();
    // Desligada no meio do caminho: não guarda nada de volta.
    if !st.data.account.rooms || hash(&Rooms::of(&st)) != here {
        return Ok(done);
    }
    done.rooms = now != here;
    st.data.recent = new.list;
    st.data.account.rooms_base = now;
    st.save();
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    const C: Client = Client { id: "app-de-teste", secret: "" };

    #[derive(Default)]
    struct Cloud {
        files: BTreeMap<String, (String, Vec<u8>)>,
        next: u32,
        challenge: String,
        dead: bool,
        asked: u32,
        /// A pessoa desmarcou a permissão.
        no_scope: bool,
    }
    /// Um Google de mentira: mesmos endereços e respostas, só neste computador.
    fn google() -> (Arc<Mutex<Cloud>>, impl Fn() -> Ends) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let cloud = Arc::new(Mutex::new(Cloud::default()));
        let c = cloud.clone();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let c = c.clone();
                std::thread::spawn(move || {
                    let mut b = vec![];
                    let at = loop {
                        let mut x = [0; 4096];
                        let n = s.read(&mut x).unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        b.extend(&x[..n]);
                        if let Some(i) = b.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&b[..at]).into_owned();
                    let len = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ")?.parse::<usize>().ok()).unwrap_or(0);
                    while b.len() < at + len {
                        let mut x = [0; 4096];
                        let n = s.read(&mut x).unwrap();
                        b.extend(&x[..n]);
                    }
                    let (code, out) = c.lock().unwrap().reply(&head, &b[at..]);
                    write!(s, "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len()).unwrap();
                    s.write_all(&out).unwrap();
                });
            }
        });
        (cloud, move || Ends { auth: format!("{base}/auth"), token: format!("{base}/token"), drive: format!("{base}/drive"), upload: format!("{base}/upload") })
    }
    impl Cloud {
        fn reply(&mut self, head: &str, body: &[u8]) -> (u16, Vec<u8>) {
            self.asked += 1;
            let mut p = head.lines().next().unwrap().split(' ');
            let (how, url) = (p.next().unwrap(), p.next().unwrap());
            let path = url.split('?').next().unwrap();
            let text = String::from_utf8_lossy(body).into_owned();
            if path == "/token" {
                let get = |k: &str| text.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).map(unescape).unwrap_or_default();
                let ok = match get("grant_type").as_str() {
                    "authorization_code" => get("code") == "abc/1" && BASE64URL_NOPAD.encode(&Sha256::digest(get("code_verifier"))) == self.challenge,
                    _ => get("refresh_token") == "r1" && !self.dead,
                };
                assert_eq!(get("client_id"), C.id);
                let scope = if self.no_scope { "openid" } else { SCOPE };
                return if ok { (200, format!(r#"{{"access_token":"a1","refresh_token":"r1","scope":"{scope}","expires_in":3599}}"#).into()) } else { (400, br#"{"error":"invalid_grant"}"#.to_vec()) };
            }
            if !head.to_lowercase().contains("authorization: bearer a1") {
                return (401, vec![]);
            }
            let id = path.rsplit('/').next().unwrap().to_owned();
            match (how, path) {
                ("GET", "/drive/about") => (200, br#"{"user":{"emailAddress":"ana@exemplo.com"}}"#.to_vec()),
                ("GET", "/drive/files") => {
                    assert!(url.contains("spaces=appDataFolder"));
                    let v: Vec<_> = self.files.iter().rev().map(|(id, (n, _))| serde_json::json!({ "id": id, "name": n })).collect();
                    (200, serde_json::json!({ "files": v }).to_string().into())
                }
                ("GET", _) => self.files.get(&id).map_or((404, vec![]), |f| (200, f.1.clone())),
                ("POST", "/upload/files") => {
                    assert!(text.contains(r#""parents":["appDataFolder"]"#));
                    let name = text.split(r#""name":""#).nth(1).unwrap().split('"').next().unwrap().to_owned();
                    let data = text.split("\r\n\r\n").nth(2).unwrap().split("\r\n--").next().unwrap();
                    self.add(&name, data);
                    (200, b"{}".to_vec())
                }
                ("PATCH", _) => {
                    self.files.get_mut(&id).unwrap().1 = body.to_vec();
                    (200, b"{}".to_vec())
                }
                ("DELETE", _) => (if self.files.remove(&id).is_some() { 204 } else { 404 }, vec![]),
                _ => (500, vec![]),
            }
        }
        fn add(&mut self, name: &str, data: &str) {
            self.next += 1;
            self.files.insert(format!("id-{}", self.next), (name.into(), data.into()));
        }
        fn text(&self, name: &str) -> String {
            self.files.values().filter(|f| f.0 == name).map(|f| String::from_utf8_lossy(&f.1).into_owned()).collect()
        }
    }

    struct Dev(std::path::PathBuf, Mutex<Store>);
    impl Drop for Dev {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }
    fn dev(name: &str) -> Dev {
        let p = std::env::temp_dir().join(format!("nexus-sync-{}", rand::random::<u64>()));
        let mut st = Store::open(&p);
        st.data.profile = Some(Profile { name: name.into(), color: 1 });
        st.data.account.on = true;
        Dev(p, Mutex::new(st))
    }
    impl Dev {
        fn run(&self, e: Ends) -> Result<Done> {
            run(&Drive::new(e, "a1"), &self.1)
        }
        fn edit<T>(&self, f: impl FnOnce(&mut Store) -> T) -> T {
            f(&mut self.1.lock().unwrap())
        }
        fn name(&self) -> String {
            self.edit(|s| s.data.profile.clone().unwrap().name)
        }
    }
    fn room(n: u8, when: u64) -> Recent {
        Recent { name: format!("Sala {n}"), room: [n; 16], hosts: vec![], when }
    }
    fn visit(url: &str) -> String {
        let at = url.strip_prefix("http://").unwrap();
        let (host, path) = at.split_once('/').unwrap();
        let mut s = TcpStream::connect(host).unwrap();
        write!(s, "GET /{path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut o = String::new();
        s.read_to_string(&mut o).ok();
        o
    }

    #[test]
    fn login_confere_o_state_e_usa_pkce() {
        let (cloud, ends) = google();
        let (l, url) = Login::begin(&ends(), C).unwrap();
        let get = |k: &str| unescape(url.split(['?', '&']).find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).unwrap());
        assert_eq!((get("scope").as_str(), get("code_challenge_method").as_str()), (SCOPE, "S256"));
        assert!(!url.contains(&l.verifier));
        cloud.lock().unwrap().challenge = get("code_challenge");
        let (back, state) = (get("redirect_uri"), get("state"));
        assert!(back.starts_with("http://127.0.0.1:"));
        let e = ends();
        let t = std::thread::spawn(move || l.finish(&e, C, &AtomicBool::new(false)));
        assert!(visit(&format!("{back}/favicon.ico")).is_empty());
        assert!(visit(&format!("{back}/?code=roubado&state=outro")).contains("404"));
        assert!(visit(&format!("{back}/?state={state}&code=abc%2F1&scope=x")).contains("Tudo certo"));
        let t = t.join().unwrap().unwrap();
        assert_eq!((t.access.as_str(), t.refresh.as_str()), ("a1", "r1"));
        assert_eq!(renew(&ends(), C, "r1").unwrap(), "a1");
        cloud.lock().unwrap().dead = true;
        assert!(renew(&ends(), C, "r1").unwrap_err().is::<SignedOut>());
    }

    #[test]
    fn login_recusado_cancelado_ou_sem_permissao() {
        let (cloud, ends) = google();
        for case in 0..3 {
            let (l, url) = Login::begin(&ends(), C).unwrap();
            let state = l.state.clone();
            let back = l.back.clone();
            cloud.lock().unwrap().challenge = url.split("code_challenge=").nth(1).unwrap().split('&').next().unwrap().into();
            cloud.lock().unwrap().no_scope = true;
            let e = ends();
            let t = std::thread::spawn(move || l.finish(&e, C, &AtomicBool::new(case == 2)));
            match case {
                0 => drop(visit(&format!("{back}/?error=access_denied&state={state}"))),
                1 => drop(visit(&format!("{back}/?code=abc%2F1&state={state}"))),
                _ => {}
            }
            let e = t.join().unwrap().err().unwrap().to_string();
            assert!(e.contains(["não foi autorizado", "permissão da pasta", "cancelado"][case]), "{e}");
        }
    }

    #[test]
    fn dois_aparelhos_se_acertam() {
        let (cloud, ends) = google();
        let (a, b) = (dev("Ana"), dev("Outro"));
        let jpg = photo::crop(&image::RgbImage::from_pixel(300, 300, image::Rgb([9, 90, 200])), 1.0, 0.5, 0.5).unwrap();
        a.edit(|s| {
            s.set_photo(&jpg).unwrap();
            s.data.sound.route = 2;
            s.data.sound.speak.echo = false;
            s.data.sound.chime_volume = 0.3;
            s.data.light = true;
        });
        assert!(a.edit(|s| pending(s)));
        assert_eq!(a.run(ends()).unwrap(), Done::default());
        assert!(!a.edit(|s| pending(s)));
        // Aparelho novo: vale o que já estava na conta.
        b.edit(|s| s.data.sound.route = 1);
        assert!(b.run(ends()).unwrap().prefs);
        assert_eq!((b.name(), b.edit(|s| (s.photo() == jpg, s.data.light, s.data.sound.route))), ("Ana".into(), (true, true, 1)));
        // O microfone de um não muda o do outro.
        assert_eq!(b.edit(|s| (s.data.sound.speak.echo, s.data.sound.chime_volume)), (true, 0.3));
        assert!(!a.edit(|s| s.data.sound.speak.echo));
        assert_eq!(b.run(ends()).unwrap(), Done::default());
        // Mudou num, chega no outro.
        b.edit(|s| s.data.status = "Estudando".into());
        b.run(ends()).unwrap();
        assert!(a.run(ends()).unwrap().prefs);
        assert_eq!(a.edit(|s| s.data.status.clone()), "Estudando");
        // Mudou nos dois: vale o de quem está usando.
        a.edit(|s| s.data.profile.as_mut().unwrap().name = "Ana A".into());
        b.edit(|s| s.data.profile.as_mut().unwrap().name = "Ana B".into());
        a.run(ends()).unwrap();
        b.run(ends()).unwrap();
        a.run(ends()).unwrap();
        assert_eq!((a.name(), b.name()), ("Ana B".into(), "Ana B".into()));
        // Dois arquivos com o mesmo nome viram um.
        let copy = cloud.lock().unwrap().text(PREFS);
        cloud.lock().unwrap().add(PREFS, &copy);
        a.edit(|s| s.data.light = false);
        a.run(ends()).unwrap();
        assert_eq!(cloud.lock().unwrap().files.len(), 1);
    }

    #[test]
    fn so_sobe_o_que_foi_combinado() {
        let (cloud, ends) = google();
        let a = dev("Ana");
        let friend = iroh::SecretKey::from_bytes(&[7; 32]).public();
        a.edit(|s| {
            s.data.recent = vec![room(1, 5)];
            s.data.input = "Microfone da Ana".into();
            s.data.people.insert(friend, crate::voice::Person { voice: 0.5, ..Default::default() });
        });
        a.run(ends()).unwrap();
        let c = cloud.lock().unwrap();
        let v: serde_json::Value = serde_json::from_str(&c.text(PREFS)).unwrap();
        let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["chat_alerts", "light", "photo", "profile", "quality", "sound", "status", "still", "v"]);
        assert!(c.files.len() == 1 && !c.text(PREFS).contains("Sala") && !c.text(PREFS).contains(&friend.to_string()) && !c.text(PREFS).contains("Microfone"));
        // Só os endereços de quem está nas salas podem aparecer, e só no arquivo delas.
        let key = a.edit(|s| s.key().public().to_string());
        assert!(!c.text(PREFS).contains(&key));
    }

    #[test]
    fn salas_so_com_a_opcao_e_somem_ao_desligar() {
        let (cloud, ends) = google();
        let (a, b) = (dev("Ana"), dev("Ana"));
        for (d, r) in [(&a, room(1, 5)), (&b, room(2, 9))] {
            d.edit(|s| {
                s.data.recent = vec![r];
                s.data.account.set_rooms(true);
            });
        }
        a.run(ends()).unwrap();
        assert!(b.run(ends()).unwrap().rooms && a.run(ends()).unwrap().rooms);
        for d in [&a, &b] {
            assert_eq!(d.edit(|s| s.data.recent.iter().map(|r| r.room[0]).collect::<Vec<_>>()), [2, 1]);
        }
        // Limpar num aparelho limpa no outro.
        a.edit(|s| s.data.recent.clear());
        a.run(ends()).unwrap();
        b.run(ends()).unwrap();
        assert!(b.edit(|s| s.data.recent.is_empty()));
        // Desligar apaga da conta, e o outro aparelho não manda de novo.
        a.edit(|s| s.data.account.set_rooms(false));
        Drive::new(ends(), "a1").wipe_rooms().unwrap();
        b.edit(|s| s.data.recent = vec![room(3, 1)]);
        b.run(ends()).unwrap();
        assert!(!b.edit(|s| s.data.account.rooms) && cloud.lock().unwrap().text(ROOMS).is_empty());
    }

    #[test]
    fn deixar_de_guardar_salas_nao_apaga_as_do_outro_aparelho() {
        let (cloud, ends) = google();
        let (a, b) = (dev("Ana"), dev("Ana"));
        a.edit(|s| {
            s.data.recent = vec![room(1, 5)];
            s.data.account.set_rooms(true);
        });
        b.edit(|s| s.data.account.set_rooms(true));
        a.run(ends()).unwrap();
        b.run(ends()).unwrap();
        // Sem internet na hora de desligar: a opção da conta ficou ligada.
        a.edit(|s| {
            s.data.keep_recent = false;
            s.data.recent.clear();
        });
        assert!(a.edit(|s| pending(s)));
        a.run(ends()).unwrap();
        b.run(ends()).unwrap();
        assert!(cloud.lock().unwrap().text(ROOMS).is_empty() && !a.edit(|s| s.data.account.rooms || pending(s)));
        assert!(a.edit(|s| s.data.recent.is_empty()));
        assert_eq!(b.edit(|s| s.data.recent.len()), 1);
    }

    #[test]
    fn apagar_da_conta_vale_para_todos_e_nada_local_se_perde() {
        let (cloud, ends) = google();
        let (a, b) = (dev("Ana"), dev("Ana"));
        a.run(ends()).unwrap();
        b.run(ends()).unwrap();
        Drive::new(ends(), "a1").wipe().unwrap();
        assert!(cloud.lock().unwrap().files.is_empty());
        b.edit(|s| s.data.status = "oi".into());
        assert!(b.run(ends()).unwrap().gone);
        assert!(cloud.lock().unwrap().files.is_empty());
        assert_eq!(b.name(), "Ana");
        assert_eq!(Drive::new(ends(), "a1").email().unwrap(), "ana@exemplo.com");
        assert!(Drive::new(ends(), "velho").list().err().unwrap().is::<SignedOut>());
    }

    #[test]
    fn dados_estranhos_na_conta_nao_estragam_nada() {
        let (cloud, ends) = google();
        let a = dev("Ana");
        a.run(ends()).unwrap();
        let good = cloud.lock().unwrap().text(PREFS);
        let set = |t: String| cloud.lock().unwrap().files.values_mut().next().unwrap().1 = t.into();
        for bad in ["lixo".to_owned(), "{}".into(), good.replace(r#""v":1"#, r#""v":2"#), "x".repeat(600 << 10)] {
            set(bad.clone());
            assert!(a.run(ends()).is_err());
            // Nem passa por cima do que não entendeu.
            assert_eq!(cloud.lock().unwrap().text(PREFS).len(), bad.len());
            assert_eq!(a.name(), "Ana");
        }
        set(good.replace(r#""photo":"""#, r#""photo":"bGl4bw==""#).replace(r#""name":"Ana""#, &format!(r#""name":"{}""#, "é".repeat(300))).replace(r#""duck":0"#, r#""duck":99"#).replace(r#""mbps":"#, r#""mbps":9"#));
        assert!(a.run(ends()).unwrap().prefs);
        assert_eq!(a.name().chars().count(), 40);
        a.edit(|s| assert!(s.photo().is_empty() && s.data.sound.listen.duck == 3 && s.data.quality.mbps <= 300));
        assert_eq!(a.run(ends()).unwrap().prefs, false);
    }

    #[test]
    fn sem_conta_nada_acontece() {
        let a = dev("Ana");
        a.edit(|s| s.data.account = Account::default());
        assert!(!a.edit(|s| pending(s)));
        assert!(client().is_none_or(|c| !c.id.is_empty()));
    }
}
