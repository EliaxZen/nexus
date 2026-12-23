//! Mensagens de texto da sala. Ficam só na memória de quem está nela; tudo que chega vem de outra pessoa.
use crate::proto::{Past, Profile};
use iroh::EndpointId;
use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const MAX_CHARS: usize = 2000;
/// Quantas mensagens a sala lembra, e quanto delas vai para quem entra depois.
pub const KEEP: usize = 200;
const KEEP_BYTES: usize = 256 * 1024;
/// Um pedaço do histórico: com folga para caber numa mensagem.
const PART_BYTES: usize = 40 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub id: u64,
    pub from: EndpointId,
    pub author: Profile,
    /// Segundos desde 1970, no relógio de quem recebeu.
    pub at: u64,
    pub text: String,
    /// Veio do histórico de outra pessoa, que poderia tê-la alterado.
    pub past: bool,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Tira controles e os caracteres que invertem a escrita, que serviriam para disfarçar um endereço.
pub fn clean(t: &str) -> Option<String> {
    let bad = |c: char| (c.is_control() && c != '\n') || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let t: String = t.chars().filter(|c| !bad(*c)).take(MAX_CHARS).collect();
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

/// Endereços `http` e `https` do texto, na ordem e sem repetir.
pub fn links(t: &str) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    for w in t.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`')) {
        let low = w.to_ascii_lowercase();
        let Some(i) = ["https://", "http://"].iter().filter_map(|p| low.find(p)).min() else { continue };
        let mut u = w[i..].trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_']);
        // "(veja https://a.com)": o parêntese é da frase, a não ser que o endereço também abra um.
        while u.ends_with(')') && u.matches(')').count() > u.matches('(').count() {
            u = &u[..u.len() - 1];
        }
        let host = u.split_once("://").map_or("", |x| x.1);
        if host.starts_with(|c: char| c.is_alphanumeric() || c == '[') && !v.iter().any(|x| x == u) {
            v.push(u.to_owned());
        }
    }
    v.truncate(5);
    v
}

/// Freio contra enxurrada: `burst` de uma vez e depois uma a cada `every`.
pub struct Brake {
    burst: f32,
    every: Duration,
    left: f32,
    last: Instant,
}
impl Brake {
    pub fn new(burst: u8, every: Duration) -> Self {
        Self { burst: burst.into(), every, left: burst.into(), last: Instant::now() }
    }
    pub fn pass(&mut self) -> bool {
        self.pass_at(Instant::now())
    }
    fn pass_at(&mut self, t: Instant) -> bool {
        self.left = (self.left + t.saturating_duration_since(self.last).as_secs_f32() / self.every.as_secs_f32()).min(self.burst);
        self.last = t;
        let ok = self.left >= 1.0;
        if ok {
            self.left -= 1.0;
        }
        ok
    }
}

#[derive(Default)]
pub struct Log(VecDeque<Line>);
impl Log {
    /// Falso se já estava aqui.
    pub fn add(&mut self, l: Line) -> bool {
        if self.0.iter().any(|x| x.id == l.id && x.from == l.from) {
            return false;
        }
        // As que chegam agora vão para o fim; as antigas, para o lugar delas.
        let i = if l.past { self.0.iter().position(|x| x.at > l.at).unwrap_or(self.0.len()) } else { self.0.len() };
        self.0.insert(i, l);
        if self.0.len() > KEEP {
            self.0.pop_front();
        }
        true
    }
    pub fn lines(&self) -> Vec<Line> {
        self.0.iter().cloned().collect()
    }
    /// As mais novas que couberem, em pedaços e da mais velha à mais nova.
    pub fn parts(&self) -> Vec<Vec<Past>> {
        let size = |l: &Line| l.text.len() + l.author.name.len() + 64;
        let mut room = KEEP_BYTES;
        let n = self.0.iter().rev().take_while(|l| room.checked_sub(size(l)).map(|r| room = r).is_some()).count();
        let (mut v, mut used) = (vec![vec![]], 0);
        for l in self.0.iter().skip(self.0.len() - n) {
            if used + size(l) > PART_BYTES {
                v.push(vec![]);
                used = 0;
            }
            used += size(l);
            v.last_mut().unwrap().push(Past { id: l.id, from: l.from, author: l.author.clone(), at: l.at, text: l.text.clone() });
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::SecretKey;

    fn line(id: u64, at: u64, text: &str, past: bool) -> Line {
        Line { id, from: SecretKey::from_bytes(&[1; 32]).public(), author: Profile { name: "Ana".into(), color: 0 }, at, text: text.into(), past }
    }

    #[test]
    fn texto_de_fora_chega_limpo_e_com_limite() {
        assert_eq!(clean(" oi\u{7}\u{202e}\nBia \r\n").as_deref(), Some("oi\nBia"));
        assert_eq!(clean(" \n\u{0} "), None);
        assert_eq!(clean(&"é".repeat(MAX_CHARS + 50)).unwrap().chars().count(), MAX_CHARS);
    }

    #[test]
    fn so_vira_link_o_que_e_http() {
        assert_eq!(links("veja (https://a.com/x_(1)), http://b.com. e https://a.com/x_(1)"), ["https://a.com/x_(1)", "http://b.com"]);
        assert_eq!(links("HTTPS://A.com"), ["HTTPS://A.com"]);
        assert!(links("file:///c:/x.exe javascript:alert(1) nexus://x https:// https://-a www.a.com").is_empty());
        assert_eq!(links(&(0..20).map(|i| format!("https://a.com/{i} ")).collect::<String>()).len(), 5);
    }

    #[test]
    fn o_freio_deixa_conversar_e_segura_enxurrada() {
        let mut b = Brake::new(3, Duration::from_secs(1));
        let t = Instant::now();
        assert_eq!((0..9).filter(|_| b.pass_at(t)).count(), 3);
        assert!(b.pass_at(t + Duration::from_secs(1)) && !b.pass_at(t + Duration::from_secs(1)));
    }

    #[test]
    fn historico_entra_no_lugar_sem_repetir_e_respeita_os_limites() {
        let mut l = Log::default();
        assert!(l.add(line(9, 50, "ao vivo", false)));
        assert!(l.add(line(2, 20, "b", true)) && l.add(line(1, 10, "a", true)) && l.add(line(3, 60, "perdida numa queda", true)));
        assert!(!l.add(line(9, 50, "ao vivo", true)));
        assert_eq!(l.lines().iter().map(|x| x.id).collect::<Vec<_>>(), [1, 2, 9, 3]);

        let big = "x".repeat(MAX_CHARS * 4);
        (100..400).for_each(|i| drop(l.add(line(i, i, &big, false))));
        assert_eq!(l.lines().len(), KEEP);
        let parts = l.parts();
        assert_eq!(parts.last().unwrap().last().unwrap().id, 399);
        assert!(parts.iter().flatten().map(|p| p.text.len()).sum::<usize>() <= KEEP_BYTES);
        assert!(parts.iter().all(|p| postcard::to_stdvec(p).unwrap().len() < 60 * 1024));
    }
}
