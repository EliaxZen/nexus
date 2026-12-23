//! Atualização pelo próprio app: lê o `latest.json` do último lançamento no GitHub, baixa e confere a assinatura.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const LATEST: &str = "https://github.com/EliaxZen/nexus/releases/latest/download/latest.json";
/// Só arquivos assinados com a chave privada do projeto são instalados.
const PUBKEY: &str = include_str!("../update.pub");
const PLATFORM: &str = if cfg!(target_os = "android") { "android" } else { "windows" };

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Asset {
    pub url: String,
    pub signature: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    pub platforms: std::collections::BTreeMap<String, Asset>,
}

#[derive(Clone, Debug)]
pub struct Update {
    pub version: String,
    pub notes: String,
    asset: Asset,
}

fn parse(v: &str) -> Option<[u32; 3]> {
    let mut i = v.trim_start_matches('v').split('.').map(|p| p.parse().ok());
    let r = [i.next()??, i.next()??, i.next()??];
    i.next().is_none().then_some(r)
}
pub fn newer(candidate: &str, current: &str) -> bool {
    matches!((parse(candidate), parse(current)), (Some(a), Some(b)) if a > b)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(10))).timeout_recv_response(Some(Duration::from_secs(20))).build().into()
}

pub fn check() -> Result<Option<Update>> {
    check_at(LATEST)
}
pub fn check_at(url: &str) -> Result<Option<Update>> {
    let m: Manifest = serde_json::from_str(&agent().get(url).call()?.body_mut().read_to_string()?)?;
    if !newer(&m.version, crate::VERSION) {
        return Ok(None);
    }
    Ok(m.platforms.get(PLATFORM).map(|a| Update { version: m.version.clone(), notes: m.notes.clone(), asset: a.clone() }))
}

impl Update {
    pub fn download(&self, dir: &Path, progress: impl FnMut(f32)) -> Result<PathBuf> {
        self.download_with(PUBKEY, dir, progress)
    }
    fn download_with(&self, pubkey: &str, dir: &Path, mut progress: impl FnMut(f32)) -> Result<PathBuf> {
        let key = minisign_verify::PublicKey::decode(pubkey.trim()).context("chave pública")?;
        let sig = minisign_verify::Signature::decode(&self.asset.signature).context("assinatura")?;
        let mut check = key.verify_stream(&sig)?;
        std::fs::create_dir_all(dir)?;
        let ext = if cfg!(target_os = "android") { "apk" } else { "exe" };
        // A versão vem da rede e já passou por `parse`: só tem números e pontos.
        let path = dir.join(format!("nexus-{}.{ext}", self.version.trim_start_matches('v')));
        let part = path.with_extension("part");
        let mut res = agent().get(&self.asset.url).call()?;
        let total = res.body().content_length().unwrap_or(0);
        let mut body = res.body_mut().with_config().limit(1 << 30).reader();
        let mut file = std::fs::File::create(&part)?;
        let (mut buf, mut done) = (vec![0; 128 * 1024], 0u64);
        loop {
            let n = body.read(&mut buf)?;
            if n == 0 {
                break;
            }
            check.update(&buf[..n]);
            file.write_all(&buf[..n])?;
            done += n as u64;
            if total > 0 {
                progress(done as f32 / total as f32);
            }
        }
        file.sync_all()?;
        drop(file);
        let ok = check.finalize();
        if ok.is_err() {
            std::fs::remove_file(&part).ok();
        }
        ok.context("O arquivo baixado não confere com a assinatura e foi descartado.")?;
        ensure!(total == 0 || done == total, "download incompleto");
        std::fs::rename(&part, &path)?;
        Ok(path)
    }
}

/// Windows: abre o instalador em silêncio e devolve; o app deve fechar em seguida, e o instalador o reabre.
#[cfg(windows)]
pub fn install(path: &Path) -> Result<()> {
    std::process::Command::new(path).args(["/S", "/UPDATE"]).spawn()?;
    Ok(())
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
