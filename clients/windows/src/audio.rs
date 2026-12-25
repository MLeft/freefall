//! Microphone audio for Live mode: fixed-size PCM16 chunks.
//!
//! The brain takes PCM16 little-endian mono at 24 kHz (the Live agent feeds it
//! to the Live model, which resamples it for its own API). Capture hands over
//! buffers of any size; [`PcmChunker`] cuts them into 20 ms chunks and keeps
//! the remainder for the next buffer. Pure Rust, so it is tested on any OS
//! with synthetic samples.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};

pub const SAMPLE_RATE: u32 = 24_000;
pub const CHUNK_SAMPLES: usize = 480; // 20 ms
pub const CHUNK_BYTES: usize = CHUNK_SAMPLES * 2;
/// Chunks the queue holds before new data is dropped (200 ms).
pub const QUEUE_CHUNKS: usize = 10;

/// Where microphone chunks come from. A fake one feeds tests and `--fake`.
pub trait AudioSource {
    /// The next 20 ms chunk, or `None` when none is ready. An error ends the
    /// Live session (the microphone is gone).
    fn try_chunk(&mut self) -> Result<Option<Vec<u8>>, String>;
}

#[derive(Default)]
pub struct PcmChunker {
    pending: Vec<u8>,
}

impl PcmChunker {
    /// Take `bytes` of PCM16 (whole samples only) and return every complete chunk.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.pending.extend_from_slice(bytes);
        let mut out = Vec::new();
        while self.pending.len() >= CHUNK_BYTES {
            out.push(self.pending.drain(..CHUNK_BYTES).collect());
        }
        out
    }

    /// Bytes held back (less than one chunk).
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Forget a partial chunk (shutdown).
    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

/// A bounded queue between the capture thread and the session loop. A full
/// queue drops the new chunk and counts it; the capture callback never blocks.
pub struct ChunkQueue {
    tx: SyncSender<Vec<u8>>,
    dropped: Arc<AtomicU64>,
}

pub struct ChunkReceiver {
    rx: Receiver<Vec<u8>>,
    dropped: Arc<AtomicU64>,
}

pub fn chunk_queue(capacity: usize) -> (ChunkQueue, ChunkReceiver) {
    let (tx, rx) = sync_channel(capacity);
    let dropped = Arc::new(AtomicU64::new(0));
    (
        ChunkQueue {
            tx,
            dropped: dropped.clone(),
        },
        ChunkReceiver { rx, dropped },
    )
}

impl ChunkQueue {
    /// Queue a chunk without blocking. False when the queue was full or closed.
    pub fn offer(&self, chunk: Vec<u8>) -> bool {
        match self.tx.try_send(chunk) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }
}

impl ChunkReceiver {
    pub fn try_recv(&self) -> Result<Option<Vec<u8>>, String> {
        match self.rx.try_recv() {
            Ok(c) => Ok(Some(c)),
            Err(std::sync::mpsc::TryRecvError::Empty) => Ok(None),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("the microphone stopped".into()),
        }
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// Synthetic microphone for tests and `--fake`: a 440 Hz tone for
/// `voiced_ms`, then zero samples for `silence_ms`, repeated `repeat` times.
pub struct SyntheticMic {
    chunks: VecDeque<Vec<u8>>,
}

impl SyntheticMic {
    pub fn utterances(voiced_ms: u32, silence_ms: u32, repeat: u32) -> Self {
        let mut chunks = VecDeque::new();
        let mut n: u64 = 0;
        for _ in 0..repeat {
            for _ in 0..(voiced_ms / 20).max(1) {
                let mut c = Vec::with_capacity(CHUNK_BYTES);
                for _ in 0..CHUNK_SAMPLES {
                    let phase = 2.0 * std::f64::consts::PI * 440.0 * (n as f64) / f64::from(SAMPLE_RATE);
                    let sample = (0.3 * 32767.0 * phase.sin()) as i16;
                    c.extend_from_slice(&sample.to_le_bytes());
                    n += 1;
                }
                chunks.push_back(c);
            }
            for _ in 0..(silence_ms / 20) {
                chunks.push_back(vec![0u8; CHUNK_BYTES]);
            }
        }
        SyntheticMic { chunks }
    }
}

impl AudioSource for SyntheticMic {
    fn try_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        Ok(self.chunks.pop_front())
    }
}

#[cfg(windows)]
/// The default recording device, 24 kHz mono PCM16 via WASAPI (see `win::audio`).
pub fn start_mic() -> Result<Box<dyn AudioSource>, String> {
    Ok(Box::new(crate::win::audio::WasapiMic::start()?))
}

#[cfg(not(windows))]
pub fn start_mic() -> Result<Box<dyn AudioSource>, String> {
    Err("the microphone needs the Windows backends; use --fake here".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunker_cuts_whole_20ms_chunks_and_keeps_the_rest() {
        let mut c = PcmChunker::default();
        let buf = vec![1u8; CHUNK_BYTES + 10];
        assert_eq!(c.push(&buf).len(), 1);
        assert_eq!(c.pending(), 10);
        assert!(c.push(&[2u8; 3]).is_empty());
        assert_eq!(c.pending(), 13);
        // Completing the chunk yields exactly 20 ms, the rest stays pending.
        let complete = c.push(&vec![3u8; CHUNK_BYTES - 13]);
        assert_eq!(complete.len(), 1);
        assert_eq!(complete[0].len(), CHUNK_BYTES);
        assert_eq!(c.pending(), 0);
        c.clear();
    }

    #[test]
    fn a_full_queue_drops_new_chunks_and_counts_them() {
        let (tx, rx) = chunk_queue(2);
        assert!(tx.offer(vec![1u8; CHUNK_BYTES]));
        assert!(tx.offer(vec![2u8; CHUNK_BYTES]));
        assert!(!tx.offer(vec![3u8; CHUNK_BYTES]));
        assert_eq!(rx.dropped(), 1);
        assert_eq!(rx.try_recv().unwrap().unwrap().len(), CHUNK_BYTES);
        assert_eq!(rx.try_recv().unwrap().unwrap().len(), CHUNK_BYTES);
        assert!(rx.try_recv().unwrap().is_none());
        drop(tx);
        assert!(rx.try_recv().is_err(), "a closed microphone is an error");
    }

    #[test]
    fn synthetic_mic_has_voiced_and_silent_chunks_at_24khz() {
        let mut mic = SyntheticMic::utterances(40, 40, 2);
        let chunks: Vec<Vec<u8>> = std::iter::from_fn(|| mic.try_chunk().unwrap()).collect();
        assert_eq!(chunks.len(), 2 * (2 + 2));
        assert!(chunks.iter().all(|c| c.len() == CHUNK_BYTES));
        assert!(chunks[0].iter().any(|b| *b != 0), "the first chunk is the tone");
        assert!(chunks[2].iter().all(|b| *b == 0), "the third chunk is silence");
    }
}
