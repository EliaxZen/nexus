//! Placas de som no PC.
use super::Devices;
use super::ring::Ring;
use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat as F, SizedSample};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, mpsc};

/// (microfones, saídas), pelo nome que o sistema mostra.
pub fn devices() -> (Vec<String>, Vec<String>) {
    let host = cpal::default_host();
    let name = |d: cpal::Device| d.description().ok().map(|d| d.name().to_owned());
    (host.input_devices().map(|i| i.filter_map(name).collect()).unwrap_or_default(), host.output_devices().map(|i| i.filter_map(name).collect()).unwrap_or_default())
}

fn on_error(what: &'static str, lost: Arc<AtomicBool>) -> impl FnMut(cpal::Error) + Send + 'static {
    // Alguns drivers repetem a mesma queixa centenas de vezes por segundo.
    let mut told = None;
    move |e| match e.kind() {
        cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated => {
            tracing::info!("{what} trocou: {e}");
            lost.store(true, Relaxed);
        }
        // Falta pontual de som e prioridade negada não param nada.
        cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied => tracing::debug!("{what}: {e}"),
        k if told != Some(k) => {
            told = Some(k);
            tracing::warn!("{what}: {e}");
        }
        _ => {}
    }
}

fn find(name: &str, all: Result<impl Iterator<Item = cpal::Device>, cpal::Error>, default: Option<cpal::Device>) -> Result<cpal::Device> {
    if !name.is_empty()
        && let Some(d) = all.ok().and_then(|mut i| i.find(|d| d.description().is_ok_and(|x| x.name() == name)))
    {
        return Ok(d);
    }
    default.ok_or_else(|| anyhow!("nenhum aparelho encontrado"))
}

macro_rules! by_format {
    ($f:expr, $go:ident ( $($a:expr),* )) => {
        match $f {
            F::F32 => $go::<f32>($($a),*),
            F::I16 => $go::<i16>($($a),*),
            F::I32 => $go::<i32>($($a),*),
            F::I24 => $go::<cpal::I24>($($a),*),
            F::U8 => $go::<u8>($($a),*),
            F::U16 => $go::<u16>($($a),*),
            F::F64 => $go::<f64>($($a),*),
            f => Err(anyhow!("formato {f:?} não suportado")),
        }
    };
}

/// Devolve (stream, taxa, canais entregues: 1 ou 2).
pub fn input(dev: &Devices, tx: mpsc::SyncSender<Vec<f32>>, lost: Arc<AtomicBool>) -> Result<(cpal::Stream, u32, usize)> {
    let host = cpal::default_host();
    let d = find(&dev.input, host.input_devices(), host.default_input_device())?;
    let cfg = d.default_input_config().context("sem acesso")?;
    let s = by_format!(cfg.sample_format(), record(&d, cfg.config(), tx, lost))?;
    s.play()?;
    Ok((s, cfg.sample_rate(), if cfg.channels() == 2 { 2 } else { 1 }))
}

fn record<T: SizedSample>(d: &cpal::Device, c: cpal::StreamConfig, tx: mpsc::SyncSender<Vec<f32>>, lost: Arc<AtomicBool>) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    let ch = c.channels as usize;
    let take = move |d: &[T], _: &_| {
        let f = d.iter().map(|s| f32::from_sample_(*s));
        // Conjunto de vários microfones: vira um só.
        let v: Vec<f32> = if ch <= 2 { f.collect() } else { d.chunks_exact(ch).map(|x| x.iter().map(|s| f32::from_sample_(*s)).sum::<f32>() / ch as f32).collect() };
        tx.try_send(v).ok();
    };
    Ok(d.build_input_stream(c, take, on_error("microfone", lost), None)?)
}

/// Devolve (stream, taxa).
pub fn output(dev: &Devices, ring: Arc<Ring>, lost: Arc<AtomicBool>) -> Result<(cpal::Stream, u32)> {
    let host = cpal::default_host();
    let d = find(&dev.output, host.output_devices(), host.default_output_device())?;
    let cfg = d.default_output_config().context("sem acesso")?;
    let s = by_format!(cfg.sample_format(), play(&d, cfg.config(), ring, lost))?;
    s.play()?;
    Ok((s, cfg.sample_rate()))
}

fn play<T: SizedSample + FromSample<f32>>(d: &cpal::Device, c: cpal::StreamConfig, ring: Arc<Ring>, lost: Arc<AtomicBool>) -> Result<cpal::Stream> {
    let ch = c.channels as usize;
    let fill = move |d: &mut [T], _: &_| {
        let n = d.len() / ch;
        ring.take(n, |i, l, r| {
            let f = &mut d[i * ch..][..ch];
            if ch == 1 {
                f[0] = T::from_sample_((l + r) / 2.0);
            } else {
                // Caixas 5.1 e 7.1: a conversa sai nas duas da frente.
                f.fill(T::EQUILIBRIUM);
                (f[0], f[1]) = (T::from_sample_(l), T::from_sample_(r));
            }
        });
    };
    Ok(d.build_output_stream(c, fill, on_error("saída de som", lost), None)?)
}
