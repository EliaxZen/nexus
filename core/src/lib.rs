//! Núcleo do NEXUS: tudo que não é tela. O app (`app/`) só desenha e chama isto.
pub mod capture;
pub mod chat;
pub mod diag;
pub mod invite;
pub mod photo;
pub mod proto;
pub mod room;
pub mod sender;
pub mod share;
pub mod store;
pub mod sync;
pub mod update;
pub mod video;
pub mod voice;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
