//! A foto do perfil: abre o que a pessoa escolheu, recorta e reduz; confere a que vem de fora.
use anyhow::{Context, Result, ensure};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
pub use image::RgbImage;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

/// Lado da foto que viaja.
pub const SIDE: u32 = 256;
/// Até quanto dá para aproximar no recorte. Com isso o recorte menor ainda tem [`SIDE`] pontos.
pub const ZOOM: f32 = 4.0;
/// Maior arquivo que vale a pena abrir.
pub const MAX_FILE: u64 = 60 << 20;

fn read(b: &[u8], side: u32, alloc: u64, only: Option<ImageFormat>) -> Result<DynamicImage> {
    let mut r = ImageReader::new(Cursor::new(b)).with_guessed_format()?;
    ensure!(only.is_none() || r.format() == only, "formato inesperado");
    let mut l = Limits::default();
    (l.max_image_width, l.max_image_height, l.max_alloc) = (Some(side), Some(side), Some(alloc));
    r.limits(l);
    let mut d = r.into_decoder()?;
    let turn = d.orientation()?;
    let mut i = DynamicImage::from_decoder(d)?;
    i.apply_orientation(turn);
    Ok(i)
}

/// Abre a imagem escolhida, em pé e num tamanho bom para recortar.
pub fn open(b: &[u8]) -> Result<RgbImage> {
    let i = read(b, 16_384, 512 << 20, None).context("Não consegui abrir essa imagem. Use JPG, PNG ou WebP.")?;
    let small = i.width().min(i.height());
    ensure!(small >= 32, "Essa imagem é pequena demais.");
    let want = SIDE * ZOOM as u32;
    let i = if small > want {
        let to = |n: u32| (n as u64 * want as u64 / small as u64) as u32;
        i.resize_exact(to(i.width()), to(i.height()), FilterType::Triangle)
    } else {
        i
    };
    // Transparência vira branco, e não preto.
    let mut out = RgbImage::from_pixel(i.width(), i.height(), image::Rgb([255; 3]));
    for (o, p) in out.pixels_mut().zip(i.to_rgba8().pixels()) {
        let a = p[3] as u32;
        o.0 = [0, 1, 2].map(|c| ((p[c] as u32 * a + 255 * (255 - a)) / 255) as u8);
    }
    Ok(out)
}

/// O quadrado escolhido, em JPEG. `x` e `y`: o centro, de 0 a 1. Só os pontos passam: local, data e aparelho ficam para trás.
pub fn crop(i: &RgbImage, zoom: f32, x: f32, y: f32) -> Result<Vec<u8>> {
    let (w, h) = i.dimensions();
    let side = ((w.min(h) as f32 / zoom.clamp(1.0, ZOOM)) as u32).max(1);
    let from = |c: f32, n: u32| ((c.clamp(0.0, 1.0) * n as f32 - side as f32 / 2.0).max(0.0) as u32).min(n - side);
    let cut = image::imageops::crop_imm(i, from(x, w), from(y, h), side, side).to_image();
    let cut = image::imageops::resize(&cut, SIDE, SIDE, FilterType::CatmullRom);
    let mut out = vec![];
    JpegEncoder::new_with_quality(&mut out, 88).encode_image(&cut)?;
    ensure!(out.len() <= crate::proto::MAX_PHOTO, "A foto ficou grande demais.");
    Ok(out)
}

/// Lado e pontos RGBA de uma imagem pronta para a tela.
pub type Pixels = (u32, Vec<u8>);
/// Lado da cópia para os lugares pequenos: a tela não reduz tanto sem serrilhar.
pub const SMALL: u32 = 96;

/// A foto já redonda, grande e pequena. Vale para a de fora: só JPEG quadrado e pequeno passa.
pub fn round(b: &[u8]) -> Option<[Pixels; 2]> {
    if b.len() > crate::proto::MAX_PHOTO {
        return None;
    }
    let i = read(b, 512, 4 << 20, Some(ImageFormat::Jpeg)).ok()?.to_rgba8();
    if i.width() != i.height() || i.width() < 16 {
        return None;
    }
    let small = image::imageops::resize(&i, SMALL, SMALL, FilterType::Triangle);
    Some([i, small].map(mask))
}
fn mask(mut i: image::RgbaImage) -> Pixels {
    let n = i.width();
    let r = n as f32 / 2.0;
    for (x, y, p) in i.enumerate_pixels_mut() {
        let d = (x as f32 + 0.5 - r).hypot(y as f32 + 0.5 - r);
        p[3] = ((r - d + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
    }
    (n, i.into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn halves(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, _| image::Rgb(if x < w / 2 { [220, 20, 20] } else { [20, 20, 220] }))
    }
    fn jpeg(i: &RgbImage) -> Vec<u8> {
        let mut v = vec![];
        JpegEncoder::new_with_quality(&mut v, 90).encode_image(i).unwrap();
        v
    }

    #[test]
    fn recorta_onde_a_pessoa_escolheu() {
        let i = open(&jpeg(&halves(800, 400))).unwrap();
        for (x, red) in [(0.0, true), (1.0, false)] {
            let c = image::load_from_memory(&crop(&i, 2.0, x, 0.5).unwrap()).unwrap().to_rgb8();
            assert_eq!(c.dimensions(), (SIDE, SIDE));
            let p = c.get_pixel(128, 128);
            assert_eq!(p[0] > p[2], red, "{x}: {p:?}");
        }
        // Valores absurdos ficam na borda.
        assert!(crop(&i, 99.0, -5.0, f32::NAN).is_ok());
    }

    #[test]
    fn foto_deitada_fica_em_pe_e_perde_os_metadados() {
        let plain = jpeg(&halves(400, 200));
        // Um Exif de verdade, com orientação 6 (girar 90°) e um texto que não pode sair do aparelho.
        let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x02\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\x0e\x01\x02\0\x10\0\0\0\x26\0\0\0\0\0\0\0".to_vec();
        exif.extend(b"SEGREDO-GPS-123\0");
        let mut b = plain[..2].to_vec();
        b.extend([0xff, 0xe1]);
        b.extend((exif.len() as u16 + 2).to_be_bytes());
        b.extend(&exif);
        b.extend(&plain[2..]);
        let i = open(&b).unwrap();
        assert_eq!(i.dimensions(), (200, 400));
        let out = crop(&i, 1.0, 0.5, 0.0).unwrap();
        assert!(b.windows(7).any(|w| w == b"SEGREDO") && !out.windows(7).any(|w| w == b"SEGREDO") && !out.windows(4).any(|w| w == b"Exif"));
    }

    #[test]
    fn foto_de_fora_so_passa_se_for_pequena_e_quadrada() {
        let ok = crop(&halves(300, 300), 1.0, 0.5, 0.5).unwrap();
        let [(n, p), small] = round(&ok).unwrap();
        assert_eq!((small.0, small.1.len()), (SMALL, (SMALL * SMALL * 4) as usize));
        assert_eq!((n, p.len()), (SIDE, (SIDE * SIDE * 4) as usize));
        // Canto transparente, centro cheio.
        assert_eq!((p[3], p[((128 * SIDE + 128) * 4 + 3) as usize]), (0, 255));
        assert!(round(&jpeg(&halves(300, 200))).is_none());
        assert!(round(&jpeg(&RgbImage::new(600, 600))).is_none());
        let mut png = vec![];
        halves(64, 64).write_to(&mut Cursor::new(&mut png), ImageFormat::Png).unwrap();
        assert!(round(&png).is_none() && open(&png).is_ok());
        assert!(round(&ok[..ok.len() / 3]).is_none_or(|p| p[0].0 == SIDE));
        assert!(round(b"").is_none() && round(&[0xff; 70_000]).is_none() && open(b"lixo").is_err());
    }
}
