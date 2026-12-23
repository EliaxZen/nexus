//! Versão, sistema, aparelho e placa de vídeo para o relatório de queda.

pub fn describe() -> String {
    os()
}

#[cfg(target_os = "android")]
fn os() -> String {
    crate::platform::device()
}

#[cfg(not(any(windows, target_os = "android")))]
fn os() -> String {
    let name = std::fs::read_to_string("/etc/os-release").ok().and_then(|s| s.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|n| n.trim_matches('"').to_owned())));
    format!("{} · {}", name.unwrap_or_else(|| "Linux".into()), std::env::consts::ARCH)
}

#[cfg(windows)]
fn os() -> String {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1};
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_DWORD, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::{HSTRING, Interface, w};
    let key = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let text = |name: &str| {
        let mut b = [0u16; 128];
        let mut n = size_of_val(&b) as u32;
        let ok = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, &HSTRING::from(name), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr().cast()), Some(&mut n)) }.is_ok();
        if ok { String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)]) } else { String::new() }
    };
    let mut ubr = 0u32;
    let mut n = 4u32;
    unsafe { _ = RegGetValueW(HKEY_LOCAL_MACHINE, key, w!("UBR"), RRF_RT_DWORD, None, Some((&raw mut ubr).cast()), Some(&mut n)) };
    let build = text("CurrentBuildNumber");
    // O registro continua dizendo "Windows 10" no 11.
    let name = if build.parse::<u32>().is_ok_and(|b| b >= 22000) { "Windows 11" } else { "Windows 10" };
    let mut out = format!("{name} {} · compilação {build}.{ubr}", text("DisplayVersion"));
    let _s = nexus_core::diag::risky("lendo a placa de vídeo");
    if let Ok(f) = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() } {
        let mut i = 0;
        while let Ok(a) = unsafe { f.EnumAdapters1(i) } {
            i += 1;
            let Ok(d) = (unsafe { a.GetDesc1() }) else { continue };
            let gpu = String::from_utf16_lossy(&d.Description[..d.Description.iter().position(|c| *c == 0).unwrap_or(0)]);
            let v = unsafe { a.CheckInterfaceSupport(&IDXGIDevice::IID) }.unwrap_or(0);
            out += &format!("\n{gpu} · driver {}.{}.{}.{}", v >> 48 & 0xffff, v >> 32 & 0xffff, v >> 16 & 0xffff, v & 0xffff);
        }
    }
    out
}
