//! WAV replay, bounded PCM buffering, and optional live CPAL audio streams.

use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, MutexGuard,
    },
};

use super::{
    AudioSink, AudioSource, CaptureError, CHUNK_SAMPLES_16K, SAMPLE_RATE_IN, SAMPLE_RATE_OUT,
};

#[cfg(feature = "audio")]
use std::sync::{mpsc, Arc};

const TRAILING_SILENCE_SAMPLES: usize = SAMPLE_RATE_IN as usize * 2;
const DEFAULT_PCM_CAPACITY: usize = SAMPLE_RATE_OUT as usize * 10;

fn lock_mutex<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn push_bounded(queue: &mut VecDeque<f32>, capacity: usize, samples: &[f32]) {
    if capacity == 0 {
        queue.clear();
        return;
    }
    if samples.len() >= capacity {
        queue.clear();
        queue.extend(samples[samples.len() - capacity..].iter().copied());
        return;
    }

    let overflow = queue
        .len()
        .saturating_add(samples.len())
        .saturating_sub(capacity);
    for _ in 0..overflow {
        let _ = queue.pop_front();
    }
    queue.extend(samples.iter().copied());
}

/// Linearly resample mono PCM between two non-zero sample rates.
///
/// The output length is the floored input-duration ratio. Invalid zero rates or
/// lengths that cannot be represented return an empty vector.
pub fn resample_mono_linear(samples: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if samples.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return samples.to_vec();
    }

    let output_len = samples.len() as u128 * u128::from(dst_rate) / u128::from(src_rate);
    let output_len = match usize::try_from(output_len) {
        Ok(length) => length,
        Err(_) => return Vec::new(),
    };
    let mut output = Vec::with_capacity(output_len);

    for index in 0..output_len {
        let position = index as u128 * u128::from(src_rate);
        let left_index = position / u128::from(dst_rate);
        let left_index = match usize::try_from(left_index) {
            Ok(index) => index,
            Err(_) => break,
        };
        let Some(&left_sample) = samples.get(left_index) else {
            break;
        };
        let right_sample = match samples.get(left_index + 1) {
            Some(&sample) => sample,
            None => left_sample,
        };
        let fraction = (position % u128::from(dst_rate)) as f32 / dst_rate as f32;
        output.push(left_sample + (right_sample - left_sample) * fraction);
    }
    output
}

/// A file-backed 16 kHz mono audio source with optional looping.
#[derive(Debug)]
pub struct WavAudioSource {
    samples: Vec<f32>,
    cursor: Mutex<usize>,
    loop_audio: bool,
    muted: AtomicBool,
}

impl WavAudioSource {
    /// Load PCM16 or 32-bit float WAV audio, mix to mono, resample, and append
    /// two seconds of silence for clean server-side end-of-speech detection.
    pub fn from_wav(path: &Path, loop_audio: bool) -> Result<Self, CaptureError> {
        let mut reader = hound::WavReader::open(path)
            .map_err(|error| CaptureError::Audio(format!("failed to open WAV: {error}")))?;
        let spec = reader.spec();
        let channels = usize::from(spec.channels);
        if channels == 0 {
            return Err(CaptureError::Audio(
                "WAV file has zero audio channels".to_owned(),
            ));
        }
        if spec.sample_rate == 0 {
            return Err(CaptureError::Audio(
                "WAV file has a zero sample rate".to_owned(),
            ));
        }

        let mono = match (spec.sample_format, spec.bits_per_sample) {
            (hound::SampleFormat::Int, 16) => {
                read_wav_mono(&mut reader, channels, |sample: i16| {
                    sample as f32 / 32_768.0
                })?
            }
            (hound::SampleFormat::Float, 32) => {
                read_wav_mono(&mut reader, channels, |sample: f32| sample)?
            }
            (hound::SampleFormat::Int, bits) => {
                return Err(CaptureError::Audio(format!(
                    "unsupported PCM WAV bit depth: {bits}"
                )));
            }
            (hound::SampleFormat::Float, bits) => {
                return Err(CaptureError::Audio(format!(
                    "unsupported float WAV bit depth: {bits}"
                )));
            }
        };

        let mut samples = if spec.sample_rate == SAMPLE_RATE_IN {
            mono
        } else {
            resample_mono_linear(&mono, spec.sample_rate, SAMPLE_RATE_IN)
        };
        samples.resize(samples.len() + TRAILING_SILENCE_SAMPLES, 0.0);
        Ok(Self {
            samples,
            cursor: Mutex::new(0),
            loop_audio,
            muted: AtomicBool::new(false),
        })
    }

    pub fn total_chunks(&self) -> usize {
        self.samples.len().div_ceil(CHUNK_SAMPLES_16K)
    }

    /// Whether the read cursor has reached the end of the loaded samples.
    /// Looping sources wrap when the next chunk is requested.
    pub fn is_finished(&self) -> bool {
        *lock_mutex(&self.cursor) >= self.samples.len()
    }

    fn advance_cursor(&self, cursor: &mut usize) {
        if self.samples.is_empty() {
            *cursor = 0;
        } else if self.loop_audio {
            *cursor = cursor.saturating_add(CHUNK_SAMPLES_16K) % self.samples.len();
        } else {
            *cursor = cursor
                .saturating_add(CHUNK_SAMPLES_16K)
                .min(self.samples.len());
        }
    }
}

fn read_wav_mono<T, R, F>(
    reader: &mut hound::WavReader<R>,
    channels: usize,
    normalize: F,
) -> Result<Vec<f32>, CaptureError>
where
    T: hound::Sample,
    R: std::io::Read,
    F: Fn(T) -> f32,
{
    let mut mono = Vec::new();
    let mut frame_sum = 0.0_f32;
    let mut frame_len = 0_usize;

    for sample in reader.samples::<T>() {
        let sample = sample
            .map_err(|error| CaptureError::Audio(format!("failed to decode WAV: {error}")))?;
        frame_sum += normalize(sample);
        frame_len += 1;
        if frame_len == channels {
            mono.push(frame_sum / channels as f32);
            frame_sum = 0.0;
            frame_len = 0;
        }
    }
    if frame_len != 0 {
        return Err(CaptureError::Audio(
            "WAV file ends with an incomplete sample frame".to_owned(),
        ));
    }
    Ok(mono)
}

#[async_trait::async_trait]
impl AudioSource for WavAudioSource {
    async fn next_chunk_16k(&self) -> Result<Vec<f32>, CaptureError> {
        let mut cursor = lock_mutex(&self.cursor);
        if self.samples.is_empty() {
            *cursor = 0;
            return Ok(vec![0.0; CHUNK_SAMPLES_16K]);
        }
        if self.muted.load(Ordering::Acquire) {
            self.advance_cursor(&mut cursor);
            return Ok(vec![0.0; CHUNK_SAMPLES_16K]);
        }
        if self.loop_audio && *cursor >= self.samples.len() {
            *cursor = 0;
        }

        let mut chunk = vec![0.0; CHUNK_SAMPLES_16K];
        let mut written = 0;
        while written < CHUNK_SAMPLES_16K {
            if *cursor >= self.samples.len() {
                if self.loop_audio {
                    *cursor = 0;
                } else {
                    break;
                }
            }
            chunk[written] = self.samples[*cursor];
            *cursor += 1;
            written += 1;
        }
        Ok(chunk)
    }

    fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Release);
    }

    fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Acquire)
    }
}

/// A thread-safe, bounded queue of 24 kHz mono PCM samples.
#[derive(Debug)]
pub struct PcmRingBuffer {
    buffer: Mutex<VecDeque<f32>>,
    capacity: usize,
}

impl PcmRingBuffer {
    pub fn new(capacity_samples: usize) -> Self {
        Self {
            buffer: Mutex::new(VecDeque::with_capacity(capacity_samples)),
            capacity: capacity_samples,
        }
    }

    /// Fill `out` from the oldest samples and zero-fill any remainder.
    pub fn pop_into(&self, out: &mut [f32]) -> usize {
        let mut buffer = lock_mutex(&self.buffer);
        let mut read = 0;
        for slot in out {
            match buffer.pop_front() {
                Some(sample) => {
                    *slot = sample;
                    read += 1;
                }
                None => *slot = 0.0,
            }
        }
        read
    }

    pub fn len(&self) -> usize {
        lock_mutex(&self.buffer).len()
    }

    pub fn is_empty(&self) -> bool {
        lock_mutex(&self.buffer).is_empty()
    }
}

impl Default for PcmRingBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_PCM_CAPACITY)
    }
}

impl AudioSink for PcmRingBuffer {
    fn push_pcm_24k(&self, samples: &[f32]) {
        push_bounded(&mut lock_mutex(&self.buffer), self.capacity, samples);
    }

    fn flush(&self) {
        lock_mutex(&self.buffer).clear();
    }
}

#[cfg(feature = "audio")]
fn cpal_error(context: &str, error: cpal::Error) -> CaptureError {
    CaptureError::Audio(format!("{context}: {error}"))
}

#[cfg(feature = "audio")]
fn prepare_live_input(
    queue: Arc<Mutex<VecDeque<f32>>>,
    muted: Arc<AtomicBool>,
) -> Result<cpal::Stream, CaptureError> {
    use cpal::traits::{DeviceTrait, HostTrait};

    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| CaptureError::Audio("no default audio input device".to_owned()))?;
    let supported = device
        .default_input_config()
        .map_err(|error| cpal_error("failed to query default input config", error))?;
    let channels = usize::from(supported.channels());
    let sample_rate = supported.sample_rate();
    if channels == 0 || sample_rate == 0 {
        return Err(CaptureError::Audio(
            "audio input device returned an invalid stream config".to_owned(),
        ));
    }
    build_live_input_for_format(
        &device,
        supported.config(),
        supported.sample_format(),
        channels,
        sample_rate,
        queue,
        muted,
    )
}

#[cfg(feature = "audio")]
fn build_live_input<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    sample_rate: u32,
    queue: Arc<Mutex<VecDeque<f32>>>,
    muted: Arc<AtomicBool>,
) -> Result<cpal::Stream, CaptureError>
where
    T: cpal::SizedSample + Send + 'static,
    f32: cpal::FromSample<T>,
{
    use cpal::traits::DeviceTrait;

    device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _| {
                let mono: Vec<f32> = data
                    .chunks(channels)
                    .map(|frame| {
                        let sum = frame.iter().fold(0.0_f32, |sum, sample| {
                            sum + <f32 as cpal::Sample>::from_sample(*sample)
                        });
                        sum / frame.len() as f32
                    })
                    .collect();
                let converted = if sample_rate == SAMPLE_RATE_IN {
                    mono
                } else {
                    resample_mono_linear(&mono, sample_rate, SAMPLE_RATE_IN)
                };
                let mut queue = lock_mutex(&queue);
                if !muted.load(Ordering::Acquire) {
                    push_bounded(&mut queue, SAMPLE_RATE_IN as usize * 2, &converted);
                }
            },
            |error: cpal::Error| {
                tracing::warn!(%error, "live audio input stream error");
            },
            None,
        )
        .map_err(|error| cpal_error("failed to build audio input stream", error))
}

#[cfg(feature = "audio")]
fn build_live_input_for_format(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    format: cpal::SampleFormat,
    channels: usize,
    sample_rate: u32,
    queue: Arc<Mutex<VecDeque<f32>>>,
    muted: Arc<AtomicBool>,
) -> Result<cpal::Stream, CaptureError> {
    match format {
        cpal::SampleFormat::I8 => {
            build_live_input::<i8>(device, config, channels, sample_rate, queue, muted)
        }
        cpal::SampleFormat::I16 => {
            build_live_input::<i16>(device, config, channels, sample_rate, queue, muted)
        }
        cpal::SampleFormat::I24 => {
            build_live_input::<cpal::I24>(device, config, channels, sample_rate, queue, muted)
        }
        cpal::SampleFormat::I32 => {
            build_live_input::<i32>(device, config, channels, sample_rate, queue, muted)
        }
        cpal::SampleFormat::I64 => {
            build_live_input::<i64>(device, config, channels, sample_rate, queue, muted)
        }
        cpal::SampleFormat::U8 => {
            build_live_input::<u8>(device, config, channels, sample_rate, queue, muted)
        }
        cpal::SampleFormat::U16 => {
            build_live_input::<u16>(device, config, channels, sample_rate, queue, muted)
        }
        cpal::SampleFormat::U24 => {
            build_live_input::<cpal::U24>(device, config, channels, sample_rate, queue, muted)
        }
        cpal::SampleFormat::U32 => {
            build_live_input::<u32>(device, config, channels, sample_rate, queue, muted)
        }
        cpal::SampleFormat::U64 => {
            build_live_input::<u64>(device, config, channels, sample_rate, queue, muted)
        }
        cpal::SampleFormat::F32 => {
            build_live_input::<f32>(device, config, channels, sample_rate, queue, muted)
        }
        cpal::SampleFormat::F64 => {
            build_live_input::<f64>(device, config, channels, sample_rate, queue, muted)
        }
        format => Err(CaptureError::Audio(format!(
            "unsupported live input sample format: {format}"
        ))),
    }
}

#[cfg(feature = "audio")]
fn prepare_live_output(ring: Arc<PcmRingBuffer>) -> Result<cpal::Stream, CaptureError> {
    use cpal::traits::{DeviceTrait, HostTrait};

    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| CaptureError::Audio("no default audio output device".to_owned()))?;
    let supported = device
        .default_output_config()
        .map_err(|error| cpal_error("failed to query default output config", error))?;
    let channels = usize::from(supported.channels());
    let sample_rate = supported.sample_rate();
    if channels == 0 || sample_rate == 0 {
        return Err(CaptureError::Audio(
            "audio output device returned an invalid stream config".to_owned(),
        ));
    }
    build_live_output_for_format(
        &device,
        supported.config(),
        supported.sample_format(),
        channels,
        sample_rate,
        ring,
    )
}

#[cfg(feature = "audio")]
fn build_live_output<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    sample_rate: u32,
    ring: Arc<PcmRingBuffer>,
) -> Result<cpal::Stream, CaptureError>
where
    T: cpal::SizedSample + cpal::FromSample<f32> + Send + 'static,
{
    use cpal::traits::DeviceTrait;

    device
        .build_output_stream::<T, _, _>(
            config,
            move |data: &mut [T], _| {
                let device_frames = data.len() / channels;
                let source_len = device_frames
                    .saturating_mul(SAMPLE_RATE_OUT as usize)
                    .saturating_add(sample_rate as usize - 1)
                    / sample_rate as usize;
                let mut pcm_24k = vec![0.0; source_len];
                ring.pop_into(&mut pcm_24k);
                let mono = if sample_rate == SAMPLE_RATE_OUT {
                    pcm_24k
                } else {
                    resample_mono_linear(&pcm_24k, SAMPLE_RATE_OUT, sample_rate)
                };

                for (index, frame) in data.chunks_mut(channels).enumerate() {
                    let sample = match mono.get(index) {
                        Some(&sample) => sample,
                        None => 0.0,
                    };
                    let converted = <T as cpal::Sample>::from_sample(sample);
                    frame.fill(converted);
                }
            },
            |error: cpal::Error| {
                tracing::warn!(%error, "live audio output stream error");
            },
            None,
        )
        .map_err(|error| cpal_error("failed to build audio output stream", error))
}

#[cfg(feature = "audio")]
fn build_live_output_for_format(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    format: cpal::SampleFormat,
    channels: usize,
    sample_rate: u32,
    ring: Arc<PcmRingBuffer>,
) -> Result<cpal::Stream, CaptureError> {
    match format {
        cpal::SampleFormat::I8 => {
            build_live_output::<i8>(device, config, channels, sample_rate, ring)
        }
        cpal::SampleFormat::I16 => {
            build_live_output::<i16>(device, config, channels, sample_rate, ring)
        }
        cpal::SampleFormat::I24 => {
            build_live_output::<cpal::I24>(device, config, channels, sample_rate, ring)
        }
        cpal::SampleFormat::I32 => {
            build_live_output::<i32>(device, config, channels, sample_rate, ring)
        }
        cpal::SampleFormat::I64 => {
            build_live_output::<i64>(device, config, channels, sample_rate, ring)
        }
        cpal::SampleFormat::U8 => {
            build_live_output::<u8>(device, config, channels, sample_rate, ring)
        }
        cpal::SampleFormat::U16 => {
            build_live_output::<u16>(device, config, channels, sample_rate, ring)
        }
        cpal::SampleFormat::U24 => {
            build_live_output::<cpal::U24>(device, config, channels, sample_rate, ring)
        }
        cpal::SampleFormat::U32 => {
            build_live_output::<u32>(device, config, channels, sample_rate, ring)
        }
        cpal::SampleFormat::U64 => {
            build_live_output::<u64>(device, config, channels, sample_rate, ring)
        }
        cpal::SampleFormat::F32 => {
            build_live_output::<f32>(device, config, channels, sample_rate, ring)
        }
        cpal::SampleFormat::F64 => {
            build_live_output::<f64>(device, config, channels, sample_rate, ring)
        }
        format => Err(CaptureError::Audio(format!(
            "unsupported live output sample format: {format}"
        ))),
    }
}

#[cfg(feature = "audio")]
fn spawn_live_stream<F>(
    name: &str,
    stop: &Arc<AtomicBool>,
    prepare: F,
) -> Result<std::thread::JoinHandle<()>, CaptureError>
where
    F: FnOnce() -> Result<cpal::Stream, CaptureError> + Send + 'static,
{
    use cpal::traits::StreamTrait;

    let (setup_tx, setup_rx) = mpsc::channel::<Result<(), String>>();
    let thread_stop = Arc::clone(stop);
    let handle = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let stream = match prepare() {
                Ok(stream) => stream,
                Err(error) => {
                    let _ = setup_tx.send(Err(error.to_string()));
                    return;
                }
            };
            if let Err(error) = stream.play() {
                let _ = setup_tx.send(Err(error.to_string()));
                return;
            }
            if setup_tx.send(Ok(())).is_err() {
                return;
            }
            while !thread_stop.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        })
        .map_err(CaptureError::Io)?;

    match setup_rx.recv() {
        Ok(Ok(())) => Ok(handle),
        Ok(Err(message)) => {
            stop.store(true, Ordering::Release);
            let _ = handle.join();
            Err(CaptureError::Audio(message))
        }
        Err(error) => {
            stop.store(true, Ordering::Release);
            let _ = handle.join();
            Err(CaptureError::Audio(format!(
                "live audio thread stopped during setup: {error}"
            )))
        }
    }
}

#[cfg(feature = "audio")]
fn stop_live_thread(stop: &AtomicBool, thread: &Mutex<Option<std::thread::JoinHandle<()>>>) {
    stop.store(true, Ordering::Release);
    let handle = lock_mutex(thread).take();
    if let Some(handle) = handle {
        let _ = handle.join();
    }
}

/// Live default-input capture. The CPAL stream is owned by a dedicated thread.
#[cfg(feature = "audio")]
pub struct LiveAudioInput {
    queue: Arc<Mutex<VecDeque<f32>>>,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

#[cfg(feature = "audio")]
impl LiveAudioInput {
    pub fn new() -> Result<Self, CaptureError> {
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let muted = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_queue = Arc::clone(&queue);
        let thread_muted = Arc::clone(&muted);
        let thread = spawn_live_stream("hello-audio-input", &stop, move || {
            prepare_live_input(thread_queue, thread_muted)
        })?;
        Ok(Self {
            queue,
            muted,
            stop,
            thread: Mutex::new(Some(thread)),
        })
    }
}

#[cfg(feature = "audio")]
impl Drop for LiveAudioInput {
    fn drop(&mut self) {
        stop_live_thread(&self.stop, &self.thread);
    }
}

#[cfg(feature = "audio")]
#[async_trait::async_trait]
impl AudioSource for LiveAudioInput {
    async fn next_chunk_16k(&self) -> Result<Vec<f32>, CaptureError> {
        let mut queue = lock_mutex(&self.queue);
        if self.muted.load(Ordering::Acquire) {
            queue.clear();
            return Ok(vec![0.0; CHUNK_SAMPLES_16K]);
        }

        let mut chunk = vec![0.0; CHUNK_SAMPLES_16K];
        for slot in &mut chunk {
            match queue.pop_front() {
                Some(sample) => *slot = sample,
                None => break,
            }
        }
        Ok(chunk)
    }

    fn set_muted(&self, muted: bool) {
        let mut queue = lock_mutex(&self.queue);
        self.muted.store(muted, Ordering::Release);
        if muted {
            queue.clear();
        }
    }

    fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Acquire)
    }
}

/// Live 24 kHz playback backed by a bounded ring buffer.
#[cfg(feature = "audio")]
pub struct LiveAudioOutput {
    ring: Arc<PcmRingBuffer>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

#[cfg(feature = "audio")]
impl LiveAudioOutput {
    pub fn new() -> Result<Self, CaptureError> {
        let ring = Arc::new(PcmRingBuffer::default());
        let stop = Arc::new(AtomicBool::new(false));
        let thread_ring = Arc::clone(&ring);
        let thread = spawn_live_stream("hello-audio-output", &stop, move || {
            prepare_live_output(thread_ring)
        })?;
        Ok(Self {
            ring,
            stop,
            thread: Mutex::new(Some(thread)),
        })
    }
}

#[cfg(feature = "audio")]
impl Drop for LiveAudioOutput {
    fn drop(&mut self) {
        stop_live_thread(&self.stop, &self.thread);
    }
}

#[cfg(feature = "audio")]
impl AudioSink for LiveAudioOutput {
    fn push_pcm_24k(&self, samples: &[f32]) {
        self.ring.push_pcm_24k(samples);
    }

    fn flush(&self) {
        self.ring.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_path(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("eval/audio_fixtures")
            .join(name)
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[tokio::test]
    async fn wav_source_replays_fixture_and_honors_mute_and_eof() {
        let source =
            WavAudioSource::from_wav(&fixture_path("cancel-01-am_michael.wav"), false).unwrap();
        assert!(source.total_chunks() >= 2);

        let first = source.next_chunk_16k().await.unwrap();
        assert_eq!(first.len(), CHUNK_SAMPLES_16K);
        assert!(rms(&first) > 0.0001);

        source.set_muted(true);
        assert!(source.is_muted());
        let muted = source.next_chunk_16k().await.unwrap();
        assert_eq!(muted.len(), CHUNK_SAMPLES_16K);
        assert!(muted.iter().all(|sample| *sample == 0.0));

        source.set_muted(false);
        assert!(!source.is_muted());
        while !source.is_finished() {
            let chunk = source.next_chunk_16k().await.unwrap();
            assert_eq!(chunk.len(), CHUNK_SAMPLES_16K);
        }
        let eof = source.next_chunk_16k().await.unwrap();
        assert_eq!(eof.len(), CHUNK_SAMPLES_16K);
        assert!(eof.iter().all(|sample| *sample == 0.0));
        assert!(source.is_finished());
    }

    #[test]
    fn pcm_ring_buffer_pops_overflows_and_flushes() {
        let ring = PcmRingBuffer::new(4);
        ring.push_pcm_24k(&[1.0, 2.0, 3.0]);
        ring.push_pcm_24k(&[4.0, 5.0]);
        assert_eq!(ring.len(), 4);

        let mut out = [-1.0; 6];
        assert_eq!(ring.pop_into(&mut out), 4);
        assert_eq!(out, [2.0, 3.0, 4.0, 5.0, 0.0, 0.0]);
        assert!(ring.is_empty());

        ring.push_pcm_24k(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        let mut out = [0.0; 4];
        assert_eq!(ring.pop_into(&mut out), 4);
        assert_eq!(out, [3.0, 4.0, 5.0, 6.0]);

        ring.push_pcm_24k(&[7.0, 8.0]);
        ring.flush();
        assert!(ring.is_empty());
        let mut out = [9.0; 2];
        assert_eq!(ring.pop_into(&mut out), 0);
        assert_eq!(out, [0.0; 2]);

        let zero_capacity = PcmRingBuffer::new(0);
        zero_capacity.push_pcm_24k(&[1.0]);
        assert!(zero_capacity.is_empty());
    }

    #[test]
    fn linear_resampler_downsamples_and_preserves_identity() {
        let input: Vec<f32> = (0..48_000)
            .map(|index| (index % 1_000) as f32 / 1_000.0)
            .collect();
        let downsampled = resample_mono_linear(&input, 48_000, 16_000);
        assert_eq!(downsampled.len(), 16_000);
        assert_eq!(downsampled.len() * 3, input.len());

        let identity = resample_mono_linear(&input, 16_000, 16_000);
        assert_eq!(identity, input);

        let upsampled = resample_mono_linear(&[0.0, 1.0], 16_000, 32_000);
        assert_eq!(upsampled, [0.0, 0.5, 1.0, 1.0]);
        assert!(resample_mono_linear(&input, 0, 16_000).is_empty());
        assert!(resample_mono_linear(&input, 16_000, 0).is_empty());
    }
}
