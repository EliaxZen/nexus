//! Assina os arquivos de uma versão e gera o `latest.json`.
//!   nexus-release keygen <pasta>
//!   nexus-release manifest <versao> <notas.md> <url-base> <saida> windows=ARQ android=ARQ
//! A chave privada vem de NEXUS_SIGN_KEY (conteúdo do arquivo nexus-update.key).
use anyhow::{Context, Result, bail};
use std::{collections::BTreeMap, fs, io::Cursor, path::Path};

fn sign(key: &str, file: &Path) -> Result<String> {
    let sk = minisign::SecretKeyBox::from_string(key)?.into_unencrypted_secret_key()?;
    Ok(minisign::sign(None, &sk, Cursor::new(fs::read(file)?), None, None)?.into_string())
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("keygen") => {
            let dir = Path::new(a.get(1).context("pasta")?);
            let k = minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519)?;
            fs::write(dir.join("nexus-update.key"), k.sk.to_box(None)?.into_string())?;
            fs::write(dir.join("update.pub"), k.pk.to_box()?.into_string())?;
        }
        Some("sign") => print!("{}", sign(&std::env::var("NEXUS_SIGN_KEY")?, Path::new(&a[1]))?),
        Some("manifest") if a.len() > 5 => {
            let key = std::env::var("NEXUS_SIGN_KEY").context("NEXUS_SIGN_KEY")?;
            let mut platforms = BTreeMap::new();
            for p in &a[5..] {
                let (os, file) = p.split_once('=').context("use so=arquivo")?;
                let file = Path::new(file);
                let url = format!("{}/{}", a[3], file.file_name().unwrap().to_string_lossy());
                platforms.insert(os, serde_json::json!({ "url": url, "signature": sign(&key, file)? }));
            }
            let m = serde_json::json!({ "version": a[1].trim_start_matches('v'), "notes": fs::read_to_string(&a[2])?.trim(), "platforms": platforms });
            fs::write(&a[4], serde_json::to_string_pretty(&m)?)?;
        }
        _ => bail!("uso: keygen <pasta> | sign <arquivo> | manifest <versao> <notas> <url> <saida> so=arquivo..."),
    }
    Ok(())
}
