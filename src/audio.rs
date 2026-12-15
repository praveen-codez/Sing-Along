//! Listens to what the PC is playing (WASAPI loopback: the same sound that
//! goes to your speakers, no microphone) and reports vocal onsets.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::onset::OnsetDetector;

/// A running capture. Dropping it stops listening.
pub struct Listener {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    /// Starts capturing the default output device and sends the moment of
    /// each detected vocal onset.
    pub fn start(onsets: Sender<Instant>) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();
        let stop_flag = stop.clone();
        // The stream lives on its own thread for as long as we listen.
        let thread = thread::spawn(move || {
            let stream = match open_stream(onsets) {
                Ok(s) => s,
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            let _ = ready_tx.send(Ok(()));
            while !stop_flag.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(100));
            }
            drop(stream);
        });
        ready_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| anyhow!("the audio device did not start"))??;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn open_stream(onsets: Sender<Instant>) -> Result<cpal::Stream> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .context("no audio output device")?;
    let supported = device
        .default_output_config()
        .context("reading the output format")?;
    let format = supported.sample_format();
    let config = supported.config();
    let channels = config.channels as usize;
    let rate = config.sample_rate;
    let mut detector = OnsetDetector::new(rate);

    // Opening an output device for input turns on WASAPI loopback.
    let mut feed = move |frames: &mut dyn Iterator<Item = (f32, f32)>, len: usize| {
        let now = Instant::now();
        for (i, (l, r)) in frames.enumerate() {
            if detector.push(l, r).is_some() {
                // This buffer ends "now"; work back to this sample.
                let behind = (len - i) as f64 / rate as f64;
                let _ = onsets.send(now - Duration::from_secs_f64(behind));
            }
        }
    };
    let err = |e| eprintln!("audio capture error: {e}");
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_input_stream(
            config,
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                let len = data.len() / channels;
                feed(&mut stereo(data, channels, |x| x), len);
            },
            err,
            None,
        )?,
        cpal::SampleFormat::I16 => device.build_input_stream(
            config,
            move |data: &[i16], _: &cpal::InputCallbackInfo| {
                let len = data.len() / channels;
                feed(&mut stereo(data, channels, |x| x as f32 / 32768.0), len);
            },
            err,
            None,
        )?,
        cpal::SampleFormat::I32 => device.build_input_stream(
            config,
            move |data: &[i32], _: &cpal::InputCallbackInfo| {
                let len = data.len() / channels;
                feed(
                    &mut stereo(data, channels, |x| x as f32 / 2_147_483_648.0),
                    len,
                );
            },
            err,
            None,
        )?,
        other => return Err(anyhow!("unsupported audio format {other:?}")),
    };
    stream.play()?;
    Ok(stream)
}

/// Left/right pairs from interleaved samples (mono is duplicated).
fn stereo<T: Copy>(
    data: &[T],
    channels: usize,
    to_f32: impl Fn(T) -> f32,
) -> impl Iterator<Item = (f32, f32)> {
    data.chunks_exact(channels.max(1)).map(move |f| {
        let l = to_f32(f[0]);
        let r = if f.len() > 1 { to_f32(f[1]) } else { l };
        (l, r)
    })
}
