//! Preferências, identidade e salas recentes, num arquivo JSON só deste aparelho.
use crate::proto::Profile;
use crate::share::Quality;
use crate::voice::chime::Theme;
use crate::voice::{Clean, Listen, Person, Speak};
use iroh::{EndpointId, SecretKey};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Recent {
    pub name: String,
    pub room: [u8; 16],
    pub hosts: Vec<EndpointId>,
    /// Segundos desde 1970.
    pub when: u64,
}

/// Tudo que a pessoa escolheu sobre som.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    pub speak: Speak,
    pub listen: Listen,
    pub chimes: bool,
    pub chime_volume: f32,
    pub reactions: bool,
    pub reaction_volume: f32,
    pub theme: Theme,
    pub enter_muted: bool,
    /// Avisar quando falar com o microfone desligado.
    pub warn_muted: bool,
    /// Android: por onde a conversa toca (0 = o sistema decide).
    pub route: i32,
    /// Atalhos do PC: desligar o microfone, desligar o som, falar. 0 = nenhum.
    pub keys: [u32; 3],
}
impl Default for Sound {
    fn default() -> Self {
        Self { speak: Speak::default(), listen: Listen::default(), chimes: true, chime_volume: 0.7, reactions: true, reaction_volume: 0.6, theme: Theme::Soft, enter_muted: false, warn_muted: true, route: 0, keys: [0; 3] }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    key: [u8; 32],
    pub profile: Option<Profile>,
    pub light: bool,
    /// Reduzir animações.
    pub still: bool,
    /// Só existe nos arquivos da versão 0.1; vira `sound.speak.clean`.
    #[serde(skip_serializing_if = "Option::is_none")]
    noise: Option<bool>,
    pub sound: Sound,
    /// O volume de cada pessoa, só para você.
    pub people: HashMap<EndpointId, Person>,
    pub input: String,
    pub output: String,
    pub quality: Quality,
    pub recent: Vec<Recent>,
    pub skipped_update: String,
    /// Frase curta ao lado do nome.
    pub status: String,
    /// Mostrar as mensagens do chat que chegam com ele fechado.
    pub chat_alerts: bool,
    /// Lembrar as salas. Cada uma guarda a chave de entrada.
    pub keep_recent: bool,
    pub account: crate::sync::Account,
}
impl Default for Data {
    fn default() -> Self {
        Self {
            key: rand::random(),
            profile: None,
            light: false,
            still: false,
            noise: None,
            sound: Sound::default(),
            people: HashMap::new(),
            input: String::new(),
            output: String::new(),
            quality: Quality::default(),
            recent: vec![],
            skipped_update: String::new(),
            status: String::new(),
            chat_alerts: true,
            keep_recent: true,
            account: Default::default(),
        }
    }
}

pub struct Store {
    path: PathBuf,
    pub data: Data,
    /// Mudou e ainda não foi para o disco. Arrastar um volume muda dezenas de vezes por segundo.
    dirty: bool,
}

impl Store {
    pub fn open(dir: &Path) -> Self {
        std::fs::create_dir_all(dir).ok();
        let path = dir.join("nexus.json");
        let data = match std::fs::read(&path) {
            Err(_) => None,
            Ok(b) => serde_json::from_slice(&b)
                .inspect_err(|e| {
                    tracing::warn!("preferências ilegíveis, guardadas como nexus.json.ruim: {e}");
                    std::fs::rename(&path, path.with_extension("json.ruim")).ok();
                })
                .ok(),
        };
        let mut data: Data = data.unwrap_or_default();
        if data.noise.take() == Some(false) {
            data.sound.speak.clean = Clean::Off;
        }
        let s = Self { path, data, dirty: false };
        s.save();
        s
    }
    pub fn key(&self) -> SecretKey {
        SecretKey::from_bytes(&self.data.key)
    }
    pub fn save(&self) {
        // Grava ao lado e troca: uma queda de energia no meio não perde o arquivo.
        let tmp = self.path.with_extension("tmp");
        let r = serde_json::to_vec_pretty(&self.data).map_err(std::io::Error::other).and_then(|b| std::fs::write(&tmp, b)).and_then(|_| std::fs::rename(&tmp, &self.path));
        if let Err(e) = r {
            tracing::warn!("não salvei as preferências: {e}");
        }
    }
    /// Grava na próxima vez que [`Store::flush`] for chamado.
    pub fn touch(&mut self) {
        self.dirty = true;
    }
    pub fn flush(&mut self) {
        if std::mem::take(&mut self.dirty) {
            self.save();
        }
    }
    pub fn set_person(&mut self, id: EndpointId, p: Person) {
        // Volume normal não precisa ocupar lugar.
        if p == Person::default() {
            self.data.people.remove(&id);
        } else {
            self.data.people.insert(id, p);
        }
        self.touch();
    }
    /// A foto do perfil, já recortada; vazia = sem foto.
    pub fn photo(&self) -> Vec<u8> {
        std::fs::read(self.path.with_file_name("foto.jpg")).unwrap_or_default()
    }
    pub fn set_photo(&self, b: &[u8]) -> std::io::Result<()> {
        let p = self.path.with_file_name("foto.jpg");
        if b.is_empty() {
            return match std::fs::remove_file(p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let tmp = p.with_extension("tmp-foto");
        std::fs::write(&tmp, b)?;
        std::fs::rename(tmp, p)
    }
    pub fn remember(&mut self, r: Recent) {
        if !self.data.keep_recent {
            return;
        }
        self.data.recent.retain(|x| x.room != r.room);
        self.data.recent.insert(0, r);
        self.data.recent.truncate(20);
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identidade_e_salas_sobrevivem_e_arquivo_ruim_nao_derruba() {
        let d = std::env::temp_dir().join(format!("nexus-{}", rand::random::<u64>()));
        let mut s = Store::open(&d);
        let id = s.key().public();
        for i in 0..25u8 {
            s.remember(Recent { name: "x".into(), room: [i % 22; 16], hosts: vec![id], when: 1 });
        }
        let s = Store::open(&d);
        assert_eq!((s.key().public(), s.data.recent.len()), (id, 20));
        std::fs::write(d.join("nexus.json"), b"{quebrado").unwrap();
        assert!(Store::open(&d).data.recent.is_empty());
        assert!(d.join("nexus.json.ruim").exists());
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn preferencias_da_versao_antiga_continuam_e_o_volume_das_pessoas_fica() {
        let d = std::env::temp_dir().join(format!("nexus-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("nexus.json"), br#"{"light":true,"noise":false,"input":"Headset","output":""}"#).unwrap();
        let mut s = Store::open(&d);
        assert_eq!((s.data.light, s.data.still, s.data.sound.speak.clean, s.data.input.as_str()), (true, false, Clean::Off, "Headset"));
        let id = s.key().public();
        s.set_person(id, Person { voice: 1.6, ..Default::default() });
        s.data.sound.speak.clean = Clean::Strong;
        s.flush();
        let mut s = Store::open(&d);
        assert_eq!((s.data.people[&id].voice, s.data.sound.speak.clean), (1.6, Clean::Strong));
        s.set_person(id, Person::default());
        s.flush();
        assert!(Store::open(&d).data.people.is_empty());
        std::fs::remove_dir_all(d).ok();
    }
}
