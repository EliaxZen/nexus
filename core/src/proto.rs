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

/// O que este app entende além do básico da versão 0.1. Vai colado no fim do [`Hello`] e do [`Welcome`]:
/// a 0.1 ignora o que sobra na mensagem, e a falta disto quer dizer que do outro lado está ela.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extra {
    /// 1 = pacotes de som com hora e cópias de segurança, e [`Msg::Heard`].
    pub audio: u8,
    /// 1 = chat, reações, cartão e foto: da mensagem [`Msg::Chat`] em diante e o fluxo [`PHOTO`]. A 0.2 não manda este campo.
    pub social: u8,
}
impl Extra {
    pub const MINE: Self = Self { audio: 1, social: 1 };
    /// Campo por campo, porque cada versão manda até onde conhece. Os próximos entram no fim, e a falta vale zero.
    fn read(b: &[u8]) -> Self {
        let mut e = Self::default();
        if let Ok((audio, b)) = postcard::take_from_bytes(b) {
            e.audio = audio;
            e.social = postcard::from_bytes(b).unwrap_or_default();
        }
        e
    }
}

/// Primeiro byte de um fluxo que traz uma foto. 0 e 1 são vídeo: veja `watch_request` em `room.rs`.
pub const PHOTO: u8 = 2;
/// Foto já reduzida e recodificada por quem manda.
pub const MAX_PHOTO: usize = 64 * 1024;

/// Uma mensagem antiga, contada por alguém que já estava na sala.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Past {
    pub id: u64,
    pub from: EndpointId,
    pub author: Profile,
    pub at: u64,
    pub text: String,
}

/// O que a pessoa mostra de si e pode mudar com a sala aberta.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub profile: Profile,
    pub status: String,
    /// Muda quando a foto muda; 0 = sem foto. Quem quiser a foto pede com [`Msg::WantPhoto`].
    pub photo: u64,
}
impl Card {
    pub fn clean(mut self) -> Self {
        self.profile = self.profile.clean();
        self.status = self.status.chars().filter(|c| !c.is_control()).take(80).collect::<String>().trim().to_owned();
        self
    }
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
    // Daqui para baixo, só para quem mandou o `Extra` correspondente: a 0.1 desliga ao ver algo que não conhece.
    /// Quantos % dos seus pacotes de voz não chegaram no último segundo.
    Heard(u8),
    // Daqui para baixo, `Extra::social`.
    Chat { id: u64, text: String },
    /// Conte o que foi dito antes de eu chegar.
    WantPast,
    /// Um pedaço da resposta; o último vem com `end`.
    Past { lines: Vec<Past>, end: bool },
    /// Número da reação numa lista fixa.
    React(u8),
    Card(Card),
    WantPhoto,
}

pub async fn write<T: Serialize>(s: &mut SendStream, m: &T) -> Result<()> {
    let b = postcard::to_stdvec(m)?;
    let mut out = Vec::with_capacity(b.len() + 4);
    out.extend((b.len() as u32).to_le_bytes());
    out.extend(b);
    s.write_all(&out).await?;
    Ok(())
}

async fn body(r: &mut RecvStream) -> Result<Vec<u8>> {
    let mut n = [0; 4];
    r.read_exact(&mut n).await?;
    let n = u32::from_le_bytes(n) as usize;
    ensure!(n <= MAX_MSG, "mensagem grande demais");
    let mut b = vec![0; n];
    r.read_exact(&mut b).await?;
    Ok(b)
}

pub async fn read<T: DeserializeOwned>(r: &mut RecvStream) -> Result<T> {
    Ok(postcard::from_bytes(&body(r).await?)?)
}

/// Primeira mensagem de cada lado, com o que ele entende além do básico.
pub async fn read_first<T: DeserializeOwned>(r: &mut RecvStream) -> Result<(T, Extra)> {
    let b = body(r).await?;
    let (t, rest) = postcard::take_from_bytes(&b)?;
    Ok((t, Extra::read(rest)))
}

/// `None` = mensagem de uma versão mais nova, que esta não conhece: segue a conversa sem ela.
pub async fn read_known<T: DeserializeOwned>(r: &mut RecvStream) -> Result<Option<T>> {
    Ok(postcard::from_bytes(&body(r).await?).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Como a versão 0.1 define a primeira mensagem.
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Hello01 {
        room: [u8; 16],
        profile: Profile,
    }
    #[test]
    fn a_versao_antiga_ignora_o_extra_e_a_nova_percebe_a_falta_dele() {
        let p = Profile { name: "Ana".into(), color: 2 };
        let new = postcard::to_stdvec(&(Hello { room: [7; 16], profile: p.clone() }, Extra::MINE)).unwrap();
        assert_eq!(postcard::from_bytes::<Hello01>(&new).unwrap(), Hello01 { room: [7; 16], profile: p.clone() });
        let old = postcard::to_stdvec(&Hello01 { room: [7; 16], profile: p }).unwrap();
        let (_, rest) = postcard::take_from_bytes::<Hello>(&old).unwrap();
        assert_eq!(Extra::read(rest), Extra::default());
    }

    /// Como a versão 0.2 define o que vem depois da primeira mensagem.
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Extra02 {
        audio: u8,
    }
    #[test]
    fn a_0_2_entende_o_extra_novo_e_a_nova_entende_o_dela() {
        let new = postcard::to_stdvec(&Extra::MINE).unwrap();
        assert_eq!(postcard::from_bytes::<Extra02>(&new).unwrap(), Extra02 { audio: 1 });
        assert_eq!(Extra::read(&postcard::to_stdvec(&Extra02 { audio: 1 }).unwrap()), Extra { audio: 1, social: 0 });
        // Uma versão futura, com mais campos.
        assert_eq!(Extra::read(&[1, 1, 7, 9]), Extra::MINE);
    }

    #[test]
    fn os_numeros_das_mensagens_nao_mudam() {
        let n = |m: &Msg| postcard::to_stdvec(m).unwrap()[0];
        let card = Card { profile: Profile { name: "Ana".into(), color: 0 }, status: String::new(), photo: 0 };
        let all = [
            Msg::State(State::default()), Msg::Peers(vec![]), Msg::Watch(true), Msg::KeyFrame, Msg::Got(0), Msg::Bye, Msg::Heard(0),
            Msg::Chat { id: 0, text: String::new() }, Msg::WantPast, Msg::Past { lines: vec![], end: true }, Msg::React(0), Msg::Card(card), Msg::WantPhoto,
        ];
        assert_eq!(all.iter().map(n).collect::<Vec<_>>(), (0..13).collect::<Vec<u8>>());
    }
}
