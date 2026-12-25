//! WASAPI microphone capture for Live mode. Windows only.
//!
//! A dedicated thread owns the COM objects and pushes 20 ms PCM16 24 kHz mono
//! chunks into a bounded queue; the Live loop drains it. Shared mode with
//! AUTOCONVERTPCM lets Windows resample the device mix to our fixed format, so
//! no manual resampling is needed. Dropping the `WasapiMic` stops the capture.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture, eConsole,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::audio::{AudioSource, ChunkQueue, ChunkReceiver, PcmChunker, QUEUE_CHUNKS, SAMPLE_RATE, chunk_queue};

/// 100 ms shared-mode buffer (in 100 ns units), the smallest windows-rs / WASAPI examples use.
const BUFFER_HNS: i64 = 1_000_000;

pub struct WasapiMic {
    rx: ChunkReceiver,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl WasapiMic {
    pub fn start() -> Result<WasapiMic, String> {
        let (tx, rx) = chunk_queue(QUEUE_CHUNKS);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let (ready_tx, ready_rx) = channel::<Result<(), String>>();
        let thread = std::thread::Builder::new()
            .name("freefall-mic".into())
            .spawn(move || capture_thread(tx, thread_stop, ready_tx))
            .map_err(|e| format!("cannot start the microphone thread: {e}"))?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(WasapiMic {
                rx,
                stop,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                let _ = thread.join();
                Err("the microphone did not start in time".into())
            }
        }
    }
}

impl AudioSource for WasapiMic {
    fn try_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        self.rx.try_recv()
    }
}

impl Drop for WasapiMic {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn capture_thread(tx: ChunkQueue, stop: Arc<AtomicBool>, ready: Sender<Result<(), String>>) {
    // COM is per thread; win::init made the session thread MTA, this one its own apartment.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if hr.is_err() {
        let _ = ready.send(Err(format!("audio COM: {}", windows::core::Error::from(hr))));
        return;
    }
    if let Err(e) = capture_loop(tx, stop, &ready) {
        let _ = ready.send(Err(e));
    }
    unsafe { CoUninitialize() };
}

fn capture_loop(tx: ChunkQueue, stop: Arc<AtomicBool>, ready: &Sender<Result<(), String>>) -> Result<(), String> {
    let enumerator: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(|e| format!("audio endpoint: {e}"))?;
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) }
        .map_err(|e| format!("no microphone (no default recording device): {e}"))?;
    let client: IAudioClient =
        unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|e| format!("microphone open failed: {e}"))?;
    // 16-bit PCM, mono, 24 kHz: the format the brain's Live agent takes.
    let format = WAVEFORMATEX {
        wFormatTag: 1, // WAVE_FORMAT_PCM
        nChannels: 1,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER_HNS, 0, &format, None) }
        .map_err(|e| format!("microphone format rejected: {e}"))?;
    let event: HANDLE =
        unsafe { CreateEventW(None, false, false, None) }.map_err(|e| format!("microphone event: {e}"))?;
    let result = (|| {
        unsafe { client.SetEventHandle(event) }.map_err(|e| format!("microphone event handle: {e}"))?;
        let capture: IAudioCaptureClient =
            unsafe { client.GetService() }.map_err(|e| format!("microphone capture service: {e}"))?;
        unsafe { client.Start() }.map_err(|e| format!("microphone start failed: {e}"))?;
        let _ = ready.send(Ok(()));
        let mut chunker = PcmChunker::default();
        while !stop.load(Ordering::Relaxed) {
            let wait = unsafe { WaitForSingleObject(event, 100) };
            if wait != WAIT_OBJECT_0 && wait != WAIT_TIMEOUT {
                return Err("microphone wait failed".into());
            }
            loop {
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames: u32 = 0;
                let mut flags: u32 = 0;
                unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }
                    .map_err(|e| format!("microphone read failed: {e}"))?;
                if frames == 0 {
                    let _ = unsafe { capture.ReleaseBuffer(0) };
                    break;
                }
                let bytes = frames as usize * 2;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    for chunk in chunker.push(&vec![0u8; bytes]) {
                        tx.offer(chunk);
                    }
                } else {
                    let slice = unsafe { std::slice::from_raw_parts(data, bytes) };
                    for chunk in chunker.push(slice) {
                        tx.offer(chunk);
                    }
                }
                unsafe { capture.ReleaseBuffer(frames) }.map_err(|e| format!("microphone buffer release: {e}"))?;
            }
        }
        Ok(())
    })();
    let _ = unsafe { client.Stop() };
    let _ = unsafe { CloseHandle(event) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    #[ignore = "needs a real recording device"]
    fn captures_pcm16_24khz_chunks_from_the_default_microphone() {
        let mut mic = WasapiMic::start().expect("open the default microphone");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got = Vec::new();
        while Instant::now() < deadline && got.is_empty() {
            if let Some(chunk) = mic.try_chunk().expect("microphone read") {
                got.push(chunk);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!got.is_empty(), "no audio chunk within 5 s");
        assert_eq!(got[0].len(), crate::audio::CHUNK_BYTES);
        drop(mic); // stops the capture thread
    }
}
