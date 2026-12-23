//! Placas de som no Android, pelo AAudio. Feito à mão porque o cpal não deixa dizer que é uma ligação,
//! e é isso que permite falar com o celular no ouvido e usar o microfone do fone Bluetooth.
use super::ring::Ring;
use super::{Devices, RATE};
use anyhow::{Result, ensure};
use ndk_sys as ffi;
use std::ffi::{CStr, c_void};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, mpsc};

/// No Android quem escolhe o aparelho é a rota (`Sound.kt`).
pub fn devices() -> (Vec<String>, Vec<String>) {
    (vec![], vec![])
}

type Call = Box<dyn FnMut(&mut [f32]) + Send>;
struct User {
    call: Call,
    ch: usize,
    lost: Arc<AtomicBool>,
}
pub struct Stream {
    st: *mut ffi::AAudioStream,
    user: *mut User,
}
impl Drop for Stream {
    fn drop(&mut self) {
        // `close` só volta depois da última chamada de volta; aí o estado pode ser solto.
        unsafe {
            ffi::AAudioStream_requestStop(self.st);
            ffi::AAudioStream_close(self.st);
            drop(Box::from_raw(self.user));
        }
    }
}

unsafe extern "C" fn data(_: *mut ffi::AAudioStream, user: *mut c_void, buf: *mut c_void, frames: i32) -> ffi::aaudio_data_callback_result_t {
    let u = unsafe { &mut *user.cast::<User>() };
    (u.call)(unsafe { std::slice::from_raw_parts_mut(buf.cast::<f32>(), frames.max(0) as usize * u.ch) });
    ffi::AAUDIO_CALLBACK_RESULT_CONTINUE as ffi::aaudio_data_callback_result_t
}
/// Tirou o fone ou trocou a rota: o app abre de novo. Fechar aqui dentro travaria.
unsafe extern "C" fn error(_: *mut ffi::AAudioStream, user: *mut c_void, _: ffi::aaudio_result_t) {
    unsafe { &*user.cast::<User>() }.lost.store(true, Relaxed);
}

/// Estas funções só existem do Android 9 em diante; no 8 o som abre como mídia comum.
unsafe fn optional(name: &CStr, b: *mut ffi::AAudioStreamBuilder, value: i32) {
    unsafe {
        let f = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
        if !f.is_null() {
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut ffi::AAudioStreamBuilder, i32)>(f)(b, value);
        }
    }
}

fn open(input: bool, ch: usize, voice: bool, lost: Arc<AtomicBool>, call: Call) -> Result<(Stream, u32)> {
    let user = Box::into_raw(Box::new(User { call, ch, lost }));
    let (mut b, mut st) = (null_mut(), null_mut());
    let r = unsafe {
        let r = ffi::AAudio_createStreamBuilder(&mut b);
        if r != 0 {
            drop(Box::from_raw(user));
            anyhow::bail!("AAudio {r}");
        }
        ffi::AAudioStreamBuilder_setDirection(b, if input { ffi::AAUDIO_DIRECTION_INPUT } else { ffi::AAUDIO_DIRECTION_OUTPUT } as _);
        ffi::AAudioStreamBuilder_setFormat(b, ffi::AAUDIO_FORMAT_PCM_FLOAT as _);
        ffi::AAudioStreamBuilder_setChannelCount(b, ch as i32);
        ffi::AAudioStreamBuilder_setSampleRate(b, RATE as i32);
        ffi::AAudioStreamBuilder_setPerformanceMode(b, ffi::AAUDIO_PERFORMANCE_MODE_LOW_LATENCY as _);
        if voice && input {
            optional(c"AAudioStreamBuilder_setInputPreset", b, ffi::AAUDIO_INPUT_PRESET_VOICE_COMMUNICATION as i32);
        } else if voice {
            optional(c"AAudioStreamBuilder_setUsage", b, ffi::AAUDIO_USAGE_VOICE_COMMUNICATION as i32);
            optional(c"AAudioStreamBuilder_setContentType", b, ffi::AAUDIO_CONTENT_TYPE_SPEECH as i32);
        }
        ffi::AAudioStreamBuilder_setDataCallback(b, Some(data), user.cast());
        ffi::AAudioStreamBuilder_setErrorCallback(b, Some(error), user.cast());
        let r = ffi::AAudioStreamBuilder_openStream(b, &mut st);
        ffi::AAudioStreamBuilder_delete(b);
        r
    };
    if r != 0 {
        unsafe { drop(Box::from_raw(user)) };
        anyhow::bail!("AAudio não abriu: {r}");
    }
    let s = Stream { st, user };
    unsafe {
        let burst = ffi::AAudioStream_getFramesPerBurst(st);
        if !input && burst > 0 {
            // Duas voltas de folga: o equilíbrio que o próprio Android recomenda entre atraso e falha.
            ffi::AAudioStream_setBufferSizeInFrames(st, burst * 2);
        }
        let rate = ffi::AAudioStream_getSampleRate(st) as u32;
        let r = ffi::AAudioStream_requestStart(st);
        ensure!(r == 0, "AAudio não começou: {r}");
        Ok((s, rate))
    }
}

pub fn input(dev: &Devices, tx: mpsc::SyncSender<Vec<f32>>, lost: Arc<AtomicBool>) -> Result<(Stream, u32, usize)> {
    let (s, rate) = open(true, 1, dev.call, lost, Box::new(move |d| drop(tx.try_send(d.to_vec()))))?;
    Ok((s, rate, 1))
}

pub fn output(dev: &Devices, ring: Arc<Ring>, lost: Arc<AtomicBool>) -> Result<(Stream, u32)> {
    let fill = move |d: &mut [f32]| ring.take(d.len() / 2, |i, l, r| (d[i * 2], d[i * 2 + 1]) = (l, r));
    open(false, 2, dev.call, lost, Box::new(fill))
}
