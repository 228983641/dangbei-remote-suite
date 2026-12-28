//! Ultra-low-latency LAN / Tailscale UDP 16 kHz mono PCM voice relay for Dual-PC setups.
//!
//! Wire packet layout (little-endian, 16-byte header + `sample_count * 2` bytes):
//! - `[0..4]`   Magic `b"DBAU"`
//! - `[4..8]`   `token_hash: u32` (FNV-1a 32-bit hash of shared token)
//! - `[8..12]`  `seq: u32` (monotonic packet sequence number)
//! - `[12..14]` `sample_rate_khz: u16` (16)
//! - `[14..16]` `sample_count: u16` (typically 128 samples = 8 ms @ 16 kHz)
//! - `[16..]`   `sample_count` little-endian `i16` PCM samples

use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const PACKET_MAGIC: &[u8; 4] = b"DBAU";
pub const PACKET_VOICE_START: &[u8; 4] = b"DBVS";
pub const PACKET_VOICE_STOP: &[u8; 4] = b"DBVE";
pub const HEADER_LEN: usize = 16;
pub const MAX_SAMPLES_PER_PACKET: usize = 512;

/// Event received from the main PC over LAN/Tailscale UDP.
#[derive(Debug, Clone, PartialEq)]
pub enum LanAudioEvent {
    Pcm { pcm: Vec<i16>, rms: f32 },
    VoiceStart,
    VoiceStop { auto_send: bool },
}

/// Detect whether Oink KVM currently has cursor/keyboard focus moved to a remote PC.
/// When Oink hands control to a secondary PC, it shows its `OinkCursorCover` window
/// or brings `OinkForegroundOwner` to the foreground on the host PC.
pub fn is_oink_controlling_remote() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetClassNameW, GetForegroundWindow, IsWindowVisible,
    };
    use windows::core::w;

    unsafe {
        if let Ok(hwnd) = FindWindowW(w!("OinkCursorCover"), None)
            && !hwnd.is_invalid()
            && IsWindowVisible(hwnd).as_bool()
        {
            return true;
        }
        let fg = GetForegroundWindow();
        if !fg.is_invalid() {
            let mut cls = [0u16; 64];
            let n = GetClassNameW(fg, &mut cls);
            if n > 0 {
                let s = String::from_utf16_lossy(&cls[..n as usize]);
                if s == "OinkForegroundOwner" || s == "OinkCursorCover" {
                    return true;
                }
            }
        }
    }
    false
}

/// Stable 32-bit FNV-1a hash of the shared LAN token.
pub fn token_hash(token: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in token.as_bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Encode a 16 kHz mono PCM chunk into a UDP datagram.
pub fn encode_pcm_packet(token: &str, seq: u32, pcm_16k: &[i16]) -> Vec<u8> {
    let count = pcm_16k.len().min(MAX_SAMPLES_PER_PACKET);
    let mut buf = Vec::with_capacity(HEADER_LEN + count * 2);
    buf.extend_from_slice(PACKET_MAGIC);
    buf.extend_from_slice(&token_hash(token).to_le_bytes());
    buf.extend_from_slice(&seq.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(&(count as u16).to_le_bytes());
    for &s in &pcm_16k[..count] {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    buf
}

/// Encode a VoiceStart or VoiceStop control packet (16 bytes).
pub fn encode_control_packet(magic: &[u8; 4], token: &str, seq: u32, flags: u16) -> [u8; HEADER_LEN] {
    let mut buf = [0u8; HEADER_LEN];
    buf[0..4].copy_from_slice(magic);
    buf[4..8].copy_from_slice(&token_hash(token).to_le_bytes());
    buf[8..12].copy_from_slice(&seq.to_le_bytes());
    buf[12..14].copy_from_slice(&flags.to_le_bytes());
    buf
}

/// Decode any valid LAN audio or voice-control datagram.
pub fn decode_lan_packet(buf: &[u8], expected_token_hash: u32) -> Option<LanAudioEvent> {
    if buf.len() < HEADER_LEN {
        return None;
    }
    let th = u32::from_le_bytes(buf[4..8].try_into().ok()?);
    if th != expected_token_hash {
        return None;
    }
    if &buf[0..4] == PACKET_VOICE_START {
        return Some(LanAudioEvent::VoiceStart);
    }
    if &buf[0..4] == PACKET_VOICE_STOP {
        let flags = u16::from_le_bytes(buf[12..14].try_into().ok()?);
        return Some(LanAudioEvent::VoiceStop {
            auto_send: (flags & 1) != 0,
        });
    }
    let (_seq, pcm) = decode_pcm_packet(buf, expected_token_hash)?;
    let sum_sq: f64 = pcm.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    let rms = ((sum_sq / pcm.len() as f64).sqrt() / 32_768.0) as f32;
    Some(LanAudioEvent::Pcm { pcm, rms })
}

/// Decode and validate a UDP datagram into `(seq, pcm_16k)`.
pub fn decode_pcm_packet(buf: &[u8], expected_token_hash: u32) -> Option<(u32, Vec<i16>)> {
    if buf.len() < HEADER_LEN || &buf[0..4] != PACKET_MAGIC {
        return None;
    }
    let th = u32::from_le_bytes(buf[4..8].try_into().ok()?);
    if th != expected_token_hash {
        return None;
    }
    let seq = u32::from_le_bytes(buf[8..12].try_into().ok()?);
    let rate_khz = u16::from_le_bytes(buf[12..14].try_into().ok()?);
    let count = u16::from_le_bytes(buf[14..16].try_into().ok()?) as usize;
    if rate_khz != 16 || count == 0 || count > MAX_SAMPLES_PER_PACKET {
        return None;
    }
    let expected_len = HEADER_LEN + count * 2;
    if buf.len() < expected_len {
        return None;
    }
    let mut pcm = Vec::with_capacity(count);
    for chunk in buf[HEADER_LEN..expected_len].chunks_exact(2) {
        pcm.push(i16::from_le_bytes([chunk[0], chunk[1]]));
    }
    Some((seq, pcm))
}

/// Parse `"host"` or `"host:port"` with fallback `default_port`.
pub fn resolve_target_addr(target_host: &str, default_port: u16) -> Option<SocketAddr> {
    let trimmed = target_host.trim();
    if trimmed.is_empty() {
        return None;
    }
    let spec = if trimmed.contains(':') {
        trimmed.to_owned()
    } else {
        format!("{trimmed}:{default_port}")
    };
    spec.to_socket_addrs().ok()?.next()
}

/// Non-blocking UDP voice sender (used on PC A alongside local VB-Cable output).
pub struct LanAudioSender {
    socket: Option<UdpSocket>,
    target: Option<SocketAddr>,
    token: String,
    seq: AtomicU32,
    sent_packets: AtomicU64,
}

impl LanAudioSender {
    pub fn new(target_host: &str, port: u16, token: &str) -> Self {
        let target = resolve_target_addr(target_host, port);
        let socket = target.and_then(|_| {
            let s = UdpSocket::bind("0.0.0.0:0").ok()?;
            let _ = s.set_nonblocking(true);
            Some(s)
        });
        Self {
            socket,
            target,
            token: token.to_owned(),
            seq: AtomicU32::new(1),
            sent_packets: AtomicU64::new(0),
        }
    }

    pub fn is_ready(&self) -> bool {
        self.socket.is_some() && self.target.is_some()
    }

    pub fn target_addr(&self) -> Option<SocketAddr> {
        self.target
    }

    pub fn sent_packets(&self) -> u64 {
        self.sent_packets.load(Ordering::Relaxed)
    }

    pub fn send_voice_start(&self) -> bool {
        let (Some(sock), Some(addr)) = (&self.socket, self.target) else {
            return false;
        };
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let pkt = encode_control_packet(PACKET_VOICE_START, &self.token, seq, 0);
        // Send twice back-to-back over UDP for near-zero packet-loss risk on control edge
        let ok1 = sock.send_to(&pkt, addr).is_ok();
        let _ = sock.send_to(&pkt, addr);
        ok1
    }

    pub fn send_voice_stop(&self, auto_send: bool) -> bool {
        let (Some(sock), Some(addr)) = (&self.socket, self.target) else {
            return false;
        };
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let flags = if auto_send { 1u16 } else { 0u16 };
        let pkt = encode_control_packet(PACKET_VOICE_STOP, &self.token, seq, flags);
        let ok1 = sock.send_to(&pkt, addr).is_ok();
        let _ = sock.send_to(&pkt, addr);
        ok1
    }

    pub fn send_pcm_16k(&self, pcm_16k: &[i16]) -> bool {
        let (Some(sock), Some(addr)) = (&self.socket, self.target) else {
            return false;
        };
        if pcm_16k.is_empty() {
            return false;
        }
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let pkt = encode_pcm_packet(&self.token, seq, pcm_16k);
        if sock.send_to(&pkt, addr).is_ok() {
            self.sent_packets.fetch_add(1, Ordering::Relaxed);
            true
        } else {
            false
        }
    }
}

/// Background UDP voice receiver (used on PC B to feed received PCM into local VB-Cable).
pub struct LanAudioReceiver {
    stop: Arc<AtomicBool>,
    received_packets: Arc<AtomicU64>,
    bound_addr: Option<SocketAddr>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl LanAudioReceiver {
    pub fn start<F>(port: u16, token: &str, mut on_event: F) -> std::io::Result<Self>
    where
        F: FnMut(LanAudioEvent) + Send + 'static,
    {
        let sock = UdpSocket::bind(("0.0.0.0", port))?;
        sock.set_read_timeout(Some(Duration::from_millis(200)))?;
        let bound_addr = sock.local_addr().ok();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let received_packets = Arc::new(AtomicU64::new(0));
        let recv_bg = Arc::clone(&received_packets);
        let expected_hash = token_hash(token);

        let jh = thread::Builder::new()
            .name("DangbeiLanAudioRx".to_owned())
            .spawn(move || {
                let mut buf = [0u8; HEADER_LEN + MAX_SAMPLES_PER_PACKET * 2 + 64];
                while !stop_bg.load(Ordering::Acquire) {
                    match sock.recv_from(&mut buf) {
                        Ok((n, _src)) => {
                            if let Some(ev) = decode_lan_packet(&buf[..n], expected_hash) {
                                recv_bg.fetch_add(1, Ordering::Relaxed);
                                on_event(ev);
                            }
                        }
                        Err(_) => {
                            // Read timeout or transient error; check stop flag
                        }
                    }
                }
            })?;

        Ok(Self {
            stop,
            received_packets,
            bound_addr,
            handle: Mutex::new(Some(jh)),
        })
    }

    pub fn bound_addr(&self) -> Option<SocketAddr> {
        self.bound_addr
    }

    pub fn received_packets(&self) -> u64 {
        self.received_packets.load(Ordering::Relaxed)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(mut guard) = self.handle.lock()
            && let Some(jh) = guard.take()
        {
            let _ = jh.join();
        }
    }
}

impl Drop for LanAudioReceiver {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn packet_encode_decode_and_token_validation() {
        let samples: Vec<i16> = (0..128).map(|i| (i as i16 - 64) * 200).collect();
        let pkt = encode_pcm_packet("secret123", 42, &samples);
        assert_eq!(pkt.len(), HEADER_LEN + 256);

        let (seq, decoded) = decode_pcm_packet(&pkt, token_hash("secret123")).unwrap();
        assert_eq!(seq, 42);
        assert_eq!(decoded, samples);

        // Wrong token must be rejected
        assert!(decode_pcm_packet(&pkt, token_hash("wrong")).is_none());
        // Truncated packet must be rejected
        assert!(decode_pcm_packet(&pkt[..10], token_hash("secret123")).is_none());
    }

    #[test]
    fn udp_loopback_sender_and_receiver_roundtrip() {
        let (tx, rx) = mpsc::channel();
        let receiver = LanAudioReceiver::start(0, "dangbei-test", move |ev| {
            let _ = tx.send(ev);
        })
        .expect("bind receiver");

        let port = receiver.bound_addr().expect("local addr").port();
        let sender = LanAudioSender::new("127.0.0.1", port, "dangbei-test");
        assert!(sender.is_ready());

        assert!(sender.send_voice_start());
        let ev_start = rx.recv_timeout(Duration::from_secs(2)).expect("receive start");
        assert_eq!(ev_start, LanAudioEvent::VoiceStart);
        // Drain duplicate redundancy packet
        let _ = rx.recv_timeout(Duration::from_millis(100));

        let samples: Vec<i16> = vec![12000; 128];
        assert!(sender.send_pcm_16k(&samples));

        let ev_pcm = rx.recv_timeout(Duration::from_secs(2)).expect("receive pcm");
        match ev_pcm {
            LanAudioEvent::Pcm { pcm, rms } => {
                assert_eq!(pcm, samples);
                assert!(rms > 0.3);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        assert!(sender.send_voice_stop(true));
        let ev_stop = rx.recv_timeout(Duration::from_secs(2)).expect("receive stop");
        assert_eq!(ev_stop, LanAudioEvent::VoiceStop { auto_send: true });
        receiver.stop();
    }
}
