//! Preferências, identidade e salas recentes, num arquivo JSON só deste aparelho.
use crate::proto::Profile;
use crate::share::Quality;
use iroh::{EndpointId, SecretKey};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Recent {
    pub name: String,
    pub room: [u8; 16],
    pub hosts: Vec<EndpointId>,
    /// Segundos desde 1970.
    pub when: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    key: [u8; 32],
    pub profile: Option<Profile>,
    pub light: bool,
    pub noise: bool,
    pub input: String,
    pub output: String,
    pub quality: Quality,
    pub recent: Vec<Recent>,
    pub skipped_update: String,
}
impl Default for Data {
    fn default() -> Self {
        Self {
            key: rand::random(),
            profile: None,
            light: false,
            noise: true,
            input: String::new(),
            output: String::new(),
            quality: Quality::default(),
            recent: vec![],
            skipped_update: String::new(),
        }
    }
}

pub struct Store {
    path: PathBuf,
    pub data: Data,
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
        let s = Self { path, data: data.unwrap_or_default() };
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
    pub fn remember(&mut self, r: Recent) {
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
}
