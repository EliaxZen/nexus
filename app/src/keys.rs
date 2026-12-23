//! Atalhos que funcionam com o app em segundo plano. Só no Windows, e só durante a chamada.
//! Pergunta ao sistema apenas pelas teclas escolhidas; não intercepta nada, então o jogo também as recebe.

/// Uma tecla: código do Windows nos 8 bits de baixo e Ctrl, Shift e Alt em 256, 512 e 1024. 0 = nenhuma.
pub type Key = u32;

pub const GLOBAL: bool = cfg!(windows);

#[cfg(not(windows))]
mod os {
    use super::Key;
    pub fn down(_: Key) -> bool {
        false
    }
    pub fn capture() -> Option<Key> {
        None
    }
    pub fn name(_: Key) -> String {
        String::new()
    }
}

#[cfg(windows)]
mod os {
    use super::Key;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyNameTextW, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW};
    const MODS: [(i32, Key, &str); 3] = [(0x11, 256, "Ctrl"), (0x10, 512, "Shift"), (0x12, 1024, "Alt")];

    fn held(vk: i32) -> bool {
        unsafe { GetAsyncKeyState(vk) < 0 }
    }
    pub fn down(k: Key) -> bool {
        k != 0 && held((k & 0xff) as i32) && MODS.iter().all(|(vk, bit, _)| k & bit == 0 || held(*vk))
    }
    /// A tecla apertada agora. Clique esquerdo e direito não valem; Ctrl, Shift e Alt só valem acompanhados.
    pub fn capture() -> Option<Key> {
        let vk = (4..=0xfe).find(|vk| !matches!(vk, 0x07 | 0x10..=0x12 | 0x5b | 0x5c | 0xa0..=0xa5) && held(*vk))?;
        Some(MODS.iter().filter(|m| held(m.0)).fold(vk as Key, |k, m| k | m.1))
    }
    /// Nome no idioma do teclado da pessoa.
    pub fn name(k: Key) -> String {
        if k == 0 {
            return String::new();
        }
        let vk = k & 0xff;
        let base = match vk {
            4 => "Botão do meio".into(),
            5 => "Mouse lateral 1".into(),
            6 => "Mouse lateral 2".into(),
            _ => {
                let mut b = [0u16; 40];
                let n = unsafe {
                    let sc = MapVirtualKeyW(vk, MAPVK_VK_TO_VSC_EX);
                    GetKeyNameTextW((((sc & 0xff) << 16) | if sc & 0xff00 != 0 { 1 << 24 } else { 0 }) as i32, &mut b)
                };
                if n > 0 { String::from_utf16_lossy(&b[..n as usize]) } else { format!("Tecla {vk}") }
            }
        };
        MODS.iter().rev().filter(|m| k & m.1 != 0).fold(base, |s, m| format!("{}+{s}", m.2))
    }
}
pub use os::*;
