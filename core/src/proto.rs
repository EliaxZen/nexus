//! Mensagens entre aparelhos. Mudou algo aqui de forma incompatível? Aumente o número em `ALPN`.
use crate::video::Codec;
use anyhow::{Result, ensure};
use iroh::EndpointId;
use iroh::endpoint::{RecvStream, SendStream};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const ALPN: &[u8] = b"nexus/1";
const MAX_MSG: usize = 64 * 1024;
pub const MAX_FRAME: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub color: u8,
}
impl Profile {
    /// O nome vem de outra pessoa: limita o tamanho e tira caracteres de controle.
    pub fn clean(mut self) -> Self {
        self.name = self.name.chars().filter(|c| !c.is_control()).take(40).collect::<String>().trim().to_owned();
        if self.name.is_empty() {
            self.name = "Sem nome".into();
        }
        self.color %= 5;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareInfo {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: Codec,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub muted: bool,
    pub deafened: bool,
    pub share: Option<ShareInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hello {
    pub room: [u8; 16],
    pub profile: Profile,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Welcome {
    Ok { profile: Profile, room_name: String, peers: Vec<EndpointId> },
    /// A pessoa não está (mais) nessa sala.
    NotHere,
    Full,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Msg {
    State(State),
    Peers(Vec<EndpointId>),
    /// Quero (ou não quero mais) receber a sua tela.
    Watch(bool),
    /// Perdi a sequência do vídeo: mande um quadro completo.
    KeyFrame,
    /// Chegou inteiro mais um quadro deste fluxo de vídeo.
    Got(u64),
    Bye,
}

pub async fn write<T: Serialize>(s: &mut SendStream, m: &T) -> Result<()> {
    let b = postcard::to_stdvec(m)?;
    let mut out = Vec::with_capacity(b.len() + 4);
    out.extend((b.len() as u32).to_le_bytes());
    out.extend(b);
    s.write_all(&out).await?;
    Ok(())
}

pub async fn read<T: DeserializeOwned>(r: &mut RecvStream) -> Result<T> {
    let mut n = [0; 4];
    r.read_exact(&mut n).await?;
    let n = u32::from_le_bytes(n) as usize;
    ensure!(n <= MAX_MSG, "mensagem grande demais");
    let mut b = vec![0; n];
    r.read_exact(&mut b).await?;
    Ok(postcard::from_bytes(&b)?)
}
