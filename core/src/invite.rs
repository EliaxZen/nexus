//! Convite de sala: um código que cabe num link e já traz tudo para conectar, sem servidor próprio.
use anyhow::{Result, bail, ensure};
use data_encoding::BASE32_NOPAD;
use iroh::EndpointId;

pub const LINK: &str = "https://eliaxzen.github.io/nexus/#";
const MAX_HOSTS: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    /// Segredo da sala: sem ele ninguém entra.
    pub room: [u8; 16],
    /// Quem já está na sala; qualquer um deles serve de porta de entrada.
    pub hosts: Vec<EndpointId>,
}

impl Invite {
    pub fn code(&self) -> String {
        let mut b = vec![1u8];
        b.extend(self.room);
        for h in self.hosts.iter().take(MAX_HOSTS) {
            b.extend(h.as_bytes());
        }
        format!("NX{}", BASE32_NOPAD.encode(&b))
    }
    pub fn link(&self) -> String {
        format!("{LINK}{}", self.code())
    }
    /// Aceita o código, o link da página ou `nexus://CODIGO`, mesmo com texto em volta.
    pub fn parse(text: &str) -> Result<Self> {
        let Some(word) = text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() > 80).find(|w| w[..2].eq_ignore_ascii_case("NX")) else {
            bail!("Esse convite não é válido. Confira se o link foi copiado inteiro.");
        };
        let raw = BASE32_NOPAD.decode(word[2..].to_ascii_uppercase().as_bytes())?;
        ensure!(raw[0] == 1, "Este convite é de uma versão mais nova do NEXUS. Atualize o app.");
        let ids = &raw[17..];
        ensure!(!ids.is_empty() && ids.len() % 32 == 0 && ids.len() / 32 <= MAX_HOSTS, "Convite incompleto.");
        let hosts = ids.chunks(32).map(|c| Ok(EndpointId::from_bytes(c.try_into()?)?)).collect::<Result<_>>()?;
        Ok(Self { room: raw[1..17].try_into()?, hosts })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::SecretKey;
    fn sample(n: u8) -> Invite {
        Invite { room: [7; 16], hosts: (1..=n).map(|i| SecretKey::from_bytes(&[i; 32]).public()).collect() }
    }
    #[test]
    fn ida_e_volta() {
        for n in 1..=3 {
            let i = sample(n);
            assert_eq!(Invite::parse(&i.code()).unwrap(), i);
            assert_eq!(Invite::parse(&format!("entra aí: {} 😄", i.link())).unwrap(), i);
            assert_eq!(Invite::parse(&format!("nexus://{}", i.code().to_lowercase())).unwrap(), i);
        }
    }
    #[test]
    fn recusa_lixo_sem_quebrar() {
        let c = sample(1).code();
        for bad in ["", "NX", "NX-D3V42A", "https://exemplo.com", &c[..c.len() - 5], &"A".repeat(5000), &format!("NX{}", "é".repeat(90))] {
            assert!(Invite::parse(bad).is_err(), "{bad}");
        }
    }
}
