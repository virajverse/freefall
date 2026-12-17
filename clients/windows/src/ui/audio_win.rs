//! Windows waveIn / waveOut audio bridge (PCM16 24 kHz mono) for voice input
//! and Live spoken replies, plus microphone availability check.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Media::Audio::{
    HWAVEIN, HWAVEOUT, MIDI_WAVE_OPEN_TYPE, WAVE_FORMAT_PCM, WAVEFORMATEX, WAVEHDR, WHDR_DONE,
    waveInAddBuffer, waveInClose, waveInGetNumDevs, waveInOpen, waveInPrepareHeader,
    waveInStart, waveInStop, waveInUnprepareHeader, waveOutClose, waveOutGetNumDevs,
    waveOutOpen, waveOutPrepareHeader, waveOutUnprepareHeader, waveOutWrite,
};

pub const SAMPLE_RATE: u32 = 24_000;
pub const CHANNELS: u16 = 1;
pub const BITS_PER_SAMPLE: u16 = 16;

pub fn has_microphone() -> bool {
    unsafe { waveInGetNumDevs() > 0 }
}

pub fn has_speaker() -> bool {
    unsafe { waveOutGetNumDevs() > 0 }
}

fn pcm_format() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: CHANNELS,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * (CHANNELS as u32) * (BITS_PER_SAMPLE as u32 / 8),
        nBlockAlign: CHANNELS * (BITS_PER_SAMPLE / 8),
        wBitsPerSample: BITS_PER_SAMPLE,
        cbSize: 0,
    }
}

/// Captures 24 kHz mono PCM16 frames from the default Windows mic into `pcm_out`
/// and reports normalized RMS energy (`0.0..1.0`) for the Drop listening rings.
pub struct MicRecorder {
    running: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    pub samples: Arc<Mutex<Vec<u8>>>,
    pub level: Arc<Mutex<f64>>,
}

impl MicRecorder {
    pub fn start() -> Result<Self, String> {
        if !has_microphone() {
            return Err("No microphone found on this PC.".into());
        }
        let running = Arc::new(AtomicBool::new(true));
        let samples = Arc::new(Mutex::new(Vec::<u8>::new()));
        let level = Arc::new(Mutex::new(0.0f64));

        let r2 = running.clone();
        let s2 = samples.clone();
        let l2 = level.clone();
        let handle = std::thread::Builder::new()
            .name("freefall-mic".into())
            .spawn(move || {
                record_loop(r2, s2, l2);
            })
            .map_err(|e| format!("mic thread: {e}"))?;

        Ok(Self {
            running,
            handle: Some(handle),
            samples,
            level,
        })
    }

    pub fn stop(mut self) -> Vec<u8> {
        self.running.store(false, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        std::mem::take(&mut *self.samples.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

fn record_loop(running: Arc<AtomicBool>, samples: Arc<Mutex<Vec<u8>>>, level: Arc<Mutex<f64>>) {
    let fmt = pcm_format();
    let mut hwi = HWAVEIN::default();
    unsafe {
        if waveInOpen(Some(&mut hwi), u32::MAX, &fmt, None, None, MIDI_WAVE_OPEN_TYPE(0)) != 0 {
            return;
        }
        const BUF_LEN: usize = 2400; // 50 ms at 24kHz 16-bit mono
        let mut b0 = vec![0u8; BUF_LEN];
        let mut b1 = vec![0u8; BUF_LEN];
        let mut h0 = WAVEHDR {
            lpData: windows::core::PSTR(b0.as_mut_ptr()),
            dwBufferLength: BUF_LEN as u32,
            ..Default::default()
        };
        let mut h1 = WAVEHDR {
            lpData: windows::core::PSTR(b1.as_mut_ptr()),
            dwBufferLength: BUF_LEN as u32,
            ..Default::default()
        };
        let hdr_sz = std::mem::size_of::<WAVEHDR>() as u32;
        if waveInPrepareHeader(hwi, &mut h0, hdr_sz) != 0 || waveInPrepareHeader(hwi, &mut h1, hdr_sz) != 0 {
            let _ = waveInClose(hwi);
            return;
        }
        let _ = waveInAddBuffer(hwi, &mut h0, hdr_sz);
        let _ = waveInAddBuffer(hwi, &mut h1, hdr_sz);
        let _ = waveInStart(hwi);

        while running.load(Ordering::Relaxed) {
            for (hdr, buf) in [(&mut h0, &b0), (&mut h1, &b1)] {
                if (hdr.dwFlags & WHDR_DONE) != 0 {
                    let recorded = hdr.dwBytesRecorded as usize;
                    if recorded > 0 && recorded <= buf.len() {
                        let chunk = &buf[..recorded];
                        if let Ok(mut guard) = samples.lock() {
                            guard.extend_from_slice(chunk);
                        }
                        let rms = compute_rms(chunk);
                        if let Ok(mut lg) = level.lock() {
                            *lg = rms;
                        }
                    }
                    hdr.dwFlags &= !WHDR_DONE;
                    let _ = waveInAddBuffer(hwi, hdr, hdr_sz);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(12));
        }

        let _ = waveInStop(hwi);
        let _ = waveInUnprepareHeader(hwi, &mut h0, hdr_sz);
        let _ = waveInUnprepareHeader(hwi, &mut h1, hdr_sz);
        let _ = waveInClose(hwi);
    }
}

fn compute_rms(pcm: &[u8]) -> f64 {
    if pcm.len() < 2 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for pair in pcm.chunks_exact(2) {
        let s = i16::from_le_bytes([pair[0], pair[1]]) as f64 / 32768.0;
        sum += s * s;
        count += 1;
    }
    ((sum / count.max(1) as f64).sqrt() * 4.5).clamp(0.0, 1.0)
}

/// Play a PCM16 24kHz mono buffer synchronously on the default speaker.
pub fn play_pcm(pcm: &[u8]) {
    if pcm.is_empty() || !has_speaker() {
        return;
    }
    let fmt = pcm_format();
    let mut hwo = HWAVEOUT::default();
    let mut buf = pcm.to_vec();
    unsafe {
        if waveOutOpen(Some(&mut hwo), u32::MAX, &fmt, None, None, MIDI_WAVE_OPEN_TYPE(0)) != 0 {
            return;
        }
        let mut hdr = WAVEHDR {
            lpData: windows::core::PSTR(buf.as_mut_ptr()),
            dwBufferLength: buf.len() as u32,
            ..Default::default()
        };
        let hdr_sz = std::mem::size_of::<WAVEHDR>() as u32;
        if waveOutPrepareHeader(hwo, &mut hdr, hdr_sz) == 0 {
            if waveOutWrite(hwo, &mut hdr, hdr_sz) == 0 {
                while (hdr.dwFlags & WHDR_DONE) == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            let _ = waveOutUnprepareHeader(hwo, &mut hdr, hdr_sz);
        }
        let _ = waveOutClose(hwo);
    }
}

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

#[link(name = "winmm")]
unsafe extern "system" {
    fn mciSendStringW(
        command: *const u16,
        return_string: *mut u16,
        return_length: u32,
        hwnd_callback: *mut core::ffi::c_void,
    ) -> u32;
    fn mciGetErrorStringW(error: u32, text: *mut u16, length: u32) -> i32;
}

fn mci_exec(cmd: &str) -> u32 {
    let mut wide: Vec<u16> = cmd.encode_utf16().collect();
    wide.push(0);
    unsafe { mciSendStringW(wide.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut()) }
}

fn mci_error_text(rc: u32) -> String {
    let mut buf = [0u16; 256];
    let ok = unsafe { mciGetErrorStringW(rc, buf.as_mut_ptr(), buf.len() as u32) };
    if ok == 0 {
        return format!("MCI error {rc}");
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let text = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    if text.is_empty() {
        format!("MCI error {rc}")
    } else {
        format!("MCI error {rc}: {text}")
    }
}

struct ComStaGuard(bool);

impl ComStaGuard {
    fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // S_OK (0) or S_FALSE (1) both require a matching CoUninitialize.
        Self(hr.0 == 0 || hr.0 == 1)
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn pump_sta_messages() {
    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn mci_status(cmd: &str) -> String {
    let mut wide: Vec<u16> = cmd.encode_utf16().collect();
    wide.push(0);
    let mut buf = [0u16; 128];
    let rc = unsafe {
        mciSendStringW(
            wide.as_ptr(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            std::ptr::null_mut(),
        )
    };
    if rc != 0 {
        return String::new();
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

/// Play a `.mp3` or `.wav` audio file cleanly via Windows native MCI (`winmm`) on an STA COM
/// thread, stopping early if `cancel` flips true, then removing the temp file.
pub fn play_audio_file(path: &std::path::Path, cancel: &AtomicBool) -> Result<(), String> {
    static NEXT_ALIAS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    if !path.is_file() {
        return Err("TTS audio file was not created.".into());
    }
    if !has_speaker() {
        let _ = std::fs::remove_file(path);
        return Err("No speaker output device found on this PC.".into());
    }
    let _sta = ComStaGuard::enter();
    let id = NEXT_ALIAS.fetch_add(1, Ordering::Relaxed);
    let alias = format!("ff_tts_{id}");
    let quoted = path.to_string_lossy().replace('"', "");
    let open_cmd = if path.extension().and_then(|s| s.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("wav")) {
        format!("open \"{quoted}\" type waveaudio alias {alias}")
    } else {
        format!("open \"{quoted}\" type mpegvideo alias {alias}")
    };
    let open_rc = mci_exec(&open_cmd);
    if open_rc != 0 {
        let _ = std::fs::remove_file(path);
        return Err(mci_error_text(open_rc));
    }
    let play_rc = mci_exec(&format!("play {alias}"));
    if play_rc == 0 {
        let start = std::time::Instant::now();
        while !cancel.load(Ordering::Relaxed) && start.elapsed() < std::time::Duration::from_secs(90) {
            pump_sta_messages();
            let mode = mci_status(&format!("status {alias} mode"));
            if mode.is_empty() || mode.eq_ignore_ascii_case("stopped") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    let _ = mci_exec(&format!("stop {alias}"));
    let _ = mci_exec(&format!("close {alias}"));
    let _ = std::fs::remove_file(path);
    if play_rc != 0 {
        Err(mci_error_text(play_rc))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_audio_file_rejects_missing_file() {
        let cancel = AtomicBool::new(false);
        let missing = std::env::temp_dir().join("freefall_nonexistent_audio_test_12345.mp3");
        assert!(play_audio_file(&missing, &cancel).is_err());
    }
}
