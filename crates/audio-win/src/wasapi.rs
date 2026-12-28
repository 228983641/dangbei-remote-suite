use crate::resample::resample_linear_16k;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, IAudioClient, IAudioRenderClient,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, eCapture, eRender,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::Variant::{VT_BLOB, VT_LPWSTR};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::core::GUID;

/// `PKEY_Device_FriendlyName` `{a45c254e-df1c-4efd-8020-67d146a850e0}`, pid 14
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_values(
        0xa45c254e,
        0xdf1c,
        0x4efd,
        [0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0],
    ),
    pid: 14,
};

/// `PKEY_AudioEngine_DeviceFormat` `{f19f064d-082c-4e27-bc73-6882a1bb8e4c}`, pid 0
const PKEY_AUDIOENGINE_DEVICEFORMAT: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_values(
        0xf19f064d,
        0x082c,
        0x4e27,
        [0xbc, 0x73, 0x68, 0x82, 0xa1, 0xbb, 0x8e, 0x4c],
    ),
    pid: 0,
};

/// `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT` `{00000003-0000-0010-8000-00aa00389b71}`
const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_values(
    0x00000003,
    0x0000,
    0x0010,
    [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71],
);

const MAX_QUEUE_CHUNKS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub samplerate: u32,
    pub channels: u16,
    pub is_vbcable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VbCableFormatInfo {
    pub found: bool,
    pub device_name: String,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub sample_rate: u32,
    pub format_ok: bool,
}

impl Default for VbCableFormatInfo {
    fn default() -> Self {
        Self {
            found: false,
            device_name: String::new(),
            channels: 0,
            bits_per_sample: 0,
            sample_rate: 0,
            format_ok: false,
        }
    }
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let should_uninit = hr == S_OK || hr == S_FALSE;
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return Self {
                should_uninit: false,
            };
        }
        Self { should_uninit }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn read_device_id(dev: &IMMDevice) -> String {
    unsafe {
        if let Ok(pwstr) = dev.GetId() {
            let s = pwstr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pwstr.0 as *const _));
            s
        } else {
            String::new()
        }
    }
}

fn read_device_friendly_name(dev: &IMMDevice) -> String {
    unsafe {
        let Ok(store) = dev.OpenPropertyStore(STGM_READ) else {
            return String::new();
        };
        let Ok(prop) = store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) else {
            return String::new();
        };
        let raw = prop.as_raw().Anonymous.Anonymous;
        if raw.vt == VT_LPWSTR.0 && !raw.Anonymous.pwszVal.is_null() {
            windows::core::PWSTR(raw.Anonymous.pwszVal)
                .to_string()
                .unwrap_or_default()
        } else {
            prop.to_string()
        }
    }
}

pub fn is_vbcable_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("cable input") || lower.contains("vb-audio")
}

pub fn select_vbcable_device(devices: &[AudioDeviceInfo]) -> Option<AudioDeviceInfo> {
    let is_16ch = |name: &str| {
        let l = name.to_ascii_lowercase();
        l.contains("16ch") || l.contains("16 ch")
    };
    // Strictly prefer "CABLE Input" (explicitly excluding "16ch" / "16 ch") over other vb-audio devices.
    if let Some(d) = devices.iter().find(|d| {
        let l = d.name.to_ascii_lowercase();
        l.contains("cable input") && !is_16ch(&d.name)
    }) {
        return Some(d.clone());
    }
    if let Some(d) = devices
        .iter()
        .find(|d| d.is_vbcable && !is_16ch(&d.name))
    {
        return Some(d.clone());
    }
    devices.iter().find(|d| d.is_vbcable).cloned()
}

/// Enumerate active WASAPI render endpoints via `IMMDeviceEnumerator`.
pub fn list_output_devices() -> Vec<AudioDeviceInfo> {
    let _com = ComGuard::enter();
    let mut out = Vec::new();
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };
        let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return out;
        };
        let count = collection.GetCount().unwrap_or(0);
        for idx in 0..count {
            let Ok(dev) = collection.Item(idx) else {
                continue;
            };
            let id = read_device_id(&dev);
            let name = read_device_friendly_name(&dev);
            let mut samplerate = 48_000u32;
            let mut channels = 2u16;
            if let Ok(client) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                if let Ok(mix_ptr) = client.GetMixFormat() {
                    if !mix_ptr.is_null() {
                        samplerate = (*mix_ptr).nSamplesPerSec;
                        channels = (*mix_ptr).nChannels;
                        CoTaskMemFree(Some(mix_ptr as *const _));
                    }
                }
            }
            let is_vbcable = is_vbcable_name(&name);
            out.push(AudioDeviceInfo {
                id,
                name,
                samplerate,
                channels,
                is_vbcable,
            });
        }
    }
    out
}

pub fn find_vbcable_device() -> Option<AudioDeviceInfo> {
    let devs = list_output_devices();
    select_vbcable_device(&devs)
}

/// Parse a raw `WAVEFORMATEX` / `WAVEFORMATEXTENSIBLE` byte blob (as returned in
/// `PKEY_AudioEngine_DeviceFormat`). Returns `(channels, bits_per_sample, sample_rate)`.
pub fn parse_waveformat_blob(blob: &[u8]) -> Option<(u16, u16, u32)> {
    if blob.len() < std::mem::size_of::<WAVEFORMATEX>() {
        return None;
    }
    let wfx = unsafe { std::ptr::read_unaligned(blob.as_ptr() as *const WAVEFORMATEX) };
    let channels = wfx.nChannels;
    let sample_rate = wfx.nSamplesPerSec;
    let mut bits = wfx.wBitsPerSample;

    if u32::from(wfx.wFormatTag) == WAVE_FORMAT_EXTENSIBLE
        && blob.len() >= std::mem::size_of::<WAVEFORMATEXTENSIBLE>()
    {
        let wfxe =
            unsafe { std::ptr::read_unaligned(blob.as_ptr() as *const WAVEFORMATEXTENSIBLE) };
        let valid_bits = unsafe { wfxe.Samples.wValidBitsPerSample };
        if valid_bits > 0 && bits == 0 {
            bits = valid_bits;
        }
    }

    Some((channels, bits, sample_rate))
}

/// Enumerate active capture endpoints for `CABLE Output` and read `PKEY_AudioEngine_DeviceFormat`
/// via `IMMDevice::OpenPropertyStore(STGM_READ)` (NEVER `GetMixFormat()`!).
pub fn probe_vbcable_capture_format() -> VbCableFormatInfo {
    let _com = ComGuard::enter();
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return VbCableFormatInfo::default();
        };
        let Ok(collection) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else {
            return VbCableFormatInfo::default();
        };
        let count = collection.GetCount().unwrap_or(0);

        let mut candidate: Option<(IMMDevice, String)> = None;
        for idx in 0..count {
            let Ok(dev) = collection.Item(idx) else {
                continue;
            };
            let name = read_device_friendly_name(&dev);
            let lower = name.to_ascii_lowercase();
            if lower.contains("cable output") && !lower.contains("16ch") {
                candidate = Some((dev, name));
                break;
            }
            if candidate.is_none()
                && (lower.contains("cable output") || lower.contains("vb-audio"))
            {
                candidate = Some((dev, name));
            }
        }

        let Some((dev, device_name)) = candidate else {
            return VbCableFormatInfo::default();
        };

        let Ok(store) = dev.OpenPropertyStore(STGM_READ) else {
            return VbCableFormatInfo {
                found: true,
                device_name,
                ..VbCableFormatInfo::default()
            };
        };
        let Ok(prop) = store.GetValue(&PKEY_AUDIOENGINE_DEVICEFORMAT) else {
            return VbCableFormatInfo {
                found: true,
                device_name,
                ..VbCableFormatInfo::default()
            };
        };

        let mut info = VbCableFormatInfo {
            found: true,
            device_name,
            ..VbCableFormatInfo::default()
        };

        let raw = prop.as_raw().Anonymous.Anonymous;
        if raw.vt == VT_BLOB.0 {
            let blob = raw.Anonymous.blob;
            if !blob.pBlobData.is_null() && blob.cbSize > 0 {
                let slice = std::slice::from_raw_parts(blob.pBlobData, blob.cbSize as usize);
                if let Some((channels, bits, rate)) = parse_waveformat_blob(slice) {
                    info.channels = channels;
                    info.bits_per_sample = bits;
                    info.sample_rate = rate;
                    info.format_ok = channels == 1 && bits == 16 && rate == 48_000;
                }
            }
        }

        info
    }
}

#[derive(Default)]
struct BoundedAudioQueue {
    chunks: VecDeque<Vec<i16>>,
    head_offset: usize,
}

impl BoundedAudioQueue {
    fn push(&mut self, chunk: Vec<i16>) {
        if chunk.is_empty() {
            return;
        }
        if self.chunks.len() >= MAX_QUEUE_CHUNKS {
            self.chunks.pop_front();
            self.head_offset = 0;
        }
        self.chunks.push_back(chunk);
    }

    fn pull_into(&mut self, dst: &mut [i16]) -> usize {
        let mut filled = 0usize;
        while filled < dst.len() {
            let Some(front) = self.chunks.front() else {
                break;
            };
            let avail = front.len().saturating_sub(self.head_offset);
            if avail == 0 {
                self.chunks.pop_front();
                self.head_offset = 0;
                continue;
            }
            let take = avail.min(dst.len() - filled);
            dst[filled..filled + take]
                .copy_from_slice(&front[self.head_offset..self.head_offset + take]);
            filled += take;
            self.head_offset += take;
            if self.head_offset >= front.len() {
                self.chunks.pop_front();
                self.head_offset = 0;
            }
        }
        if filled < dst.len() {
            dst[filled..].fill(0);
        }
        filled
    }

    fn clear(&mut self) {
        self.chunks.clear();
        self.head_offset = 0;
    }
}

#[derive(Clone, Copy)]
enum RenderSampleFormat {
    Float32,
    Pcm16,
}

/// Thread-safe streaming WASAPI shared-mode audio sink pushing 16 kHz mono PCM to VB-Cable
/// (or a configured output device) on a 10 ms cadence with silence fill on underrun.
pub struct VirtualMicSink {
    device_name: Mutex<String>,
    queue: Arc<Mutex<BoundedAudioQueue>>,
    running: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    target_rate: Arc<AtomicU32>,
    active_device: Mutex<Option<AudioDeviceInfo>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl VirtualMicSink {
    pub fn new(device_name: impl Into<String>) -> Self {
        Self {
            device_name: Mutex::new(device_name.into()),
            queue: Arc::new(Mutex::new(BoundedAudioQueue::default())),
            running: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            target_rate: Arc::new(AtomicU32::new(48_000)),
            active_device: Mutex::new(None),
            thread: Mutex::new(None),
        }
    }

    pub fn set_device_name(&self, device_name: impl Into<String>) {
        let mut guard = self.device_name.lock().unwrap();
        *guard = device_name.into();
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn active_device_info(&self) -> Option<AudioDeviceInfo> {
        self.active_device.lock().unwrap().clone()
    }

    fn resolve_device(&self) -> Option<AudioDeviceInfo> {
        let custom = self.device_name.lock().unwrap().clone();
        let devs = list_output_devices();
        if !custom.is_empty() {
            if let Some(exact) = devs.iter().find(|d| d.name == custom) {
                return Some(exact.clone());
            }
            let lower = custom.to_ascii_lowercase();
            if let Some(partial) = devs
                .iter()
                .find(|d| d.name.to_ascii_lowercase().contains(&lower))
            {
                return Some(partial.clone());
            }
        }
        select_vbcable_device(&devs)
    }

    pub fn start(&self) -> bool {
        self.stop();
        let Some(dev) = self.resolve_device() else {
            *self.active_device.lock().unwrap() = None;
            return false;
        };

        self.stop_flag.store(false, Ordering::Release);
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(u32, AudioDeviceInfo), ()>>(1);

        let queue = Arc::clone(&self.queue);
        let running = Arc::clone(&self.running);
        let stop_flag = Arc::clone(&self.stop_flag);
        let target_rate = Arc::clone(&self.target_rate);
        let dev_id = dev.id.clone();
        let dev_clone = dev.clone();

        let handle = match thread::Builder::new()
            .name("WasapiVirtualMicSink".to_owned())
            .spawn(move || {
                run_wasapi_render_loop(
                    dev_id,
                    dev_clone,
                    queue,
                    running,
                    stop_flag,
                    target_rate,
                    init_tx,
                );
            }) {
            Ok(h) => h,
            Err(_) => return false,
        };

        match init_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok((rate, info))) => {
                self.target_rate.store(rate, Ordering::Release);
                *self.active_device.lock().unwrap() = Some(info);
                *self.thread.lock().unwrap() = Some(handle);
                true
            }
            _ => {
                self.stop_flag.store(true, Ordering::Release);
                let _ = handle.join();
                *self.active_device.lock().unwrap() = None;
                false
            }
        }
    }

    pub fn push_pcm_16k(&self, pcm_16k: &[i16]) {
        if !self.is_running() && !self.start() {
            return;
        }
        let rate = self.target_rate.load(Ordering::Acquire);
        let resampled = resample_linear_16k(pcm_16k, rate);
        let mut q = self.queue.lock().unwrap();
        q.push(resampled);
    }

    pub fn flush(&self) {
        let mut q = self.queue.lock().unwrap();
        q.clear();
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
        let handle = self.thread.lock().unwrap().take();
        if let Some(h) = handle {
            let _ = h.join();
        }
        self.running.store(false, Ordering::Release);
        self.flush();
    }
}

impl Drop for VirtualMicSink {
    fn drop(&mut self) {
        self.stop();
    }
}

unsafe fn detect_mix_sample_format(wfx: *const WAVEFORMATEX) -> Option<RenderSampleFormat> {
    if wfx.is_null() {
        return None;
    }
    let tag = unsafe { (*wfx).wFormatTag as u32 };
    let bits = unsafe { (*wfx).wBitsPerSample };
    if tag == WAVE_FORMAT_IEEE_FLOAT && bits == 32 {
        return Some(RenderSampleFormat::Float32);
    }
    if tag == WAVE_FORMAT_PCM && bits == 16 {
        return Some(RenderSampleFormat::Pcm16);
    }
    if tag == WAVE_FORMAT_EXTENSIBLE {
        let wfxe = unsafe { &*(wfx as *const WAVEFORMATEXTENSIBLE) };
        let sub_fmt = unsafe { std::ptr::addr_of!(wfxe.SubFormat).read_unaligned() };
        if sub_fmt == SUBTYPE_IEEE_FLOAT && bits == 32 {
            return Some(RenderSampleFormat::Float32);
        }
        if bits == 16 {
            return Some(RenderSampleFormat::Pcm16);
        }
    }
    None
}

fn run_wasapi_render_loop(
    device_id: String,
    dev_info: AudioDeviceInfo,
    queue: Arc<Mutex<BoundedAudioQueue>>,
    running: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    target_rate: Arc<AtomicU32>,
    init_tx: mpsc::SyncSender<Result<(u32, AudioDeviceInfo), ()>>,
) {
    let _com = ComGuard::enter();
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            let _ = init_tx.send(Err(()));
            return;
        };

        let id_wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
        let Ok(device) = enumerator.GetDevice(windows::core::PCWSTR(id_wide.as_ptr())) else {
            let _ = init_tx.send(Err(()));
            return;
        };
        let Ok(audio_client) = device.Activate::<IAudioClient>(CLSCTX_ALL, None) else {
            let _ = init_tx.send(Err(()));
            return;
        };
        let Ok(mix_ptr) = audio_client.GetMixFormat() else {
            let _ = init_tx.send(Err(()));
            return;
        };

        let mix_rate = (*mix_ptr).nSamplesPerSec;
        let mix_ch = (*mix_ptr).nChannels.max(1);
        let detected_fmt = detect_mix_sample_format(mix_ptr);

        // 40 ms shared-mode buffer (in 100-ns units)
        let buffer_duration = 400_000i64;
        let mut active_fmt = RenderSampleFormat::Float32;
        let mut active_ch = mix_ch;
        let mut initialized = false;

        if let Some(fmt) = detected_fmt {
            if audio_client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, buffer_duration, 0, mix_ptr, None)
                .is_ok()
            {
                active_fmt = fmt;
                initialized = true;
            }
        }

        if !initialized {
            // Fallback: request PCM 16-bit with AUTOCONVERTPCM | SRC_DEFAULT_QUALITY
            let pcm_ch = mix_ch.min(2);
            let pcm_wfx = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: pcm_ch,
                nSamplesPerSec: mix_rate,
                nAvgBytesPerSec: mix_rate * u32::from(pcm_ch) * 2,
                nBlockAlign: pcm_ch * 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            if audio_client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    buffer_duration,
                    0,
                    &pcm_wfx,
                    None,
                )
                .is_ok()
            {
                active_fmt = RenderSampleFormat::Pcm16;
                active_ch = pcm_ch;
                initialized = true;
            }
        }

        CoTaskMemFree(Some(mix_ptr as *const _));

        if !initialized {
            let _ = init_tx.send(Err(()));
            return;
        }

        let Ok(buffer_frames) = audio_client.GetBufferSize() else {
            let _ = init_tx.send(Err(()));
            return;
        };
        let Ok(render_client) = audio_client.GetService::<IAudioRenderClient>() else {
            let _ = init_tx.send(Err(()));
            return;
        };

        // Pre-fill 10 ms of silence before Start()
        let prefill = (mix_rate / 100).min(buffer_frames);
        if prefill > 0 {
            if let Ok(ptr) = render_client.GetBuffer(prefill) {
                let bytes = match active_fmt {
                    RenderSampleFormat::Float32 => prefill as usize * active_ch as usize * 4,
                    RenderSampleFormat::Pcm16 => prefill as usize * active_ch as usize * 2,
                };
                std::ptr::write_bytes(ptr, 0, bytes);
                let _ = render_client.ReleaseBuffer(prefill, 0);
            }
        }

        if audio_client.Start().is_err() {
            let _ = init_tx.send(Err(()));
            return;
        }

        target_rate.store(mix_rate, Ordering::Release);
        running.store(true, Ordering::Release);
        let mut updated_info = dev_info;
        updated_info.samplerate = mix_rate;
        updated_info.channels = active_ch;
        let _ = init_tx.send(Ok((mix_rate, updated_info)));

        let mut mono_scratch = Vec::<i16>::with_capacity((mix_rate as usize / 25).max(512));

        while !stop_flag.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(10));
            if stop_flag.load(Ordering::Acquire) {
                break;
            }

            let Ok(padding) = audio_client.GetCurrentPadding() else {
                break;
            };
            let avail = buffer_frames.saturating_sub(padding);
            if avail == 0 {
                continue;
            }

            mono_scratch.resize(avail as usize, 0);
            {
                let mut q = queue.lock().unwrap();
                q.pull_into(&mut mono_scratch);
            }

            let Ok(ptr) = render_client.GetBuffer(avail) else {
                break;
            };

            let ch = active_ch as usize;
            match active_fmt {
                RenderSampleFormat::Float32 => {
                    let out = std::slice::from_raw_parts_mut(ptr as *mut f32, avail as usize * ch);
                    for (i, &sample) in mono_scratch.iter().enumerate() {
                        let f = f32::from(sample) / 32_768.0;
                        let base = i * ch;
                        for c in 0..ch {
                            out[base + c] = f;
                        }
                    }
                }
                RenderSampleFormat::Pcm16 => {
                    let out = std::slice::from_raw_parts_mut(ptr as *mut i16, avail as usize * ch);
                    for (i, &sample) in mono_scratch.iter().enumerate() {
                        let base = i * ch;
                        for c in 0..ch {
                            out[base + c] = sample;
                        }
                    }
                }
            }

            let _ = render_client.ReleaseBuffer(avail, 0);
        }

        let _ = audio_client.Stop();
        running.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_cable_input_without_16ch() {
        let devs = vec![
            AudioDeviceInfo {
                id: "1".into(),
                name: "Speakers (Realtek)".into(),
                samplerate: 48_000,
                channels: 2,
                is_vbcable: false,
            },
            AudioDeviceInfo {
                id: "2".into(),
                name: "CABLE In 16ch (VB-Audio Virtual Cable)".into(),
                samplerate: 48_000,
                channels: 16,
                is_vbcable: true,
            },
            AudioDeviceInfo {
                id: "3".into(),
                name: "VB-Audio Point".into(),
                samplerate: 48_000,
                channels: 2,
                is_vbcable: true,
            },
            AudioDeviceInfo {
                id: "4".into(),
                name: "CABLE Input (VB-Audio Virtual Cable)".into(),
                samplerate: 48_000,
                channels: 2,
                is_vbcable: true,
            },
        ];
        let chosen = select_vbcable_device(&devs).unwrap();
        assert_eq!(chosen.id, "4");
    }

    #[test]
    fn parses_waveformat_blob_and_validates_vbcable_1ch_16bit_48k() {
        let wfx = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 96_000,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let bytes = unsafe {
            std::slice::from_raw_parts(
                &wfx as *const WAVEFORMATEX as *const u8,
                std::mem::size_of::<WAVEFORMATEX>(),
            )
        };
        assert_eq!(parse_waveformat_blob(bytes), Some((1, 16, 48_000)));
    }

    #[test]
    fn bounded_queue_drops_oldest_when_full() {
        let mut q = BoundedAudioQueue::default();
        for i in 0..205i16 {
            q.push(vec![i]);
        }
        assert_eq!(q.chunks.len(), MAX_QUEUE_CHUNKS);
        let mut out = [0i16; 1];
        q.pull_into(&mut out);
        assert_eq!(out[0], 5);
    }

    #[test]
    fn enumerates_wasapi_devices_and_probes_vbcable_capture() {
        let devs = list_output_devices();
        let probe = probe_vbcable_capture_format();
        if probe.found {
            assert!(probe.sample_rate > 0);
            assert!(probe.channels > 0);
        }
        // Smoke test VirtualMicSink if VB-Cable or any output device exists.
        if let Some(target) = find_vbcable_device().or_else(|| devs.into_iter().next()) {
            let sink = VirtualMicSink::new(target.name);
            if sink.start() {
                assert!(sink.is_running());
                sink.push_pcm_16k(&vec![0i16; 128]);
                thread::sleep(Duration::from_millis(30));
                sink.stop();
                assert!(!sink.is_running());
            }
        }
    }
}
