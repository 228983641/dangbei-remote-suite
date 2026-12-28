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
pub const HEADER_LEN: usize = 16;
pub const MAX_SAMPLES_PER_PACKET: usize = 512;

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
    pub fn start<F>(port: u16, token: &str, mut on_pcm: F) -> std::io::Result<Self>
    where
        F: FnMut(&[i16], f32) + Send + 'static,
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
                            if let Some((_seq, pcm)) = decode_pcm_packet(&buf[..n], expected_hash) {
                                let sum_sq: f64 =
                                    pcm.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
                                let rms =
                                    ((sum_sq / pcm.len() as f64).sqrt() / 32_768.0) as f32;
                                recv_bg.fetch_add(1, Ordering::Relaxed);
                                on_pcm(&pcm, rms);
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
        let receiver = LanAudioReceiver::start(0, "dangbei-test", move |pcm, rms| {
            let _ = tx.send((pcm.to_vec(), rms));
        })
        .expect("bind receiver");

        let port = receiver.bound_addr().expect("local addr").port();
        let sender = LanAudioSender::new("127.0.0.1", port, "dangbei-test");
        assert!(sender.is_ready());

        let samples: Vec<i16> = vec![12000; 128];
        assert!(sender.send_pcm_16k(&samples));

        let (got, rms) = rx.recv_timeout(Duration::from_secs(2)).expect("receive pcm");
        assert_eq!(got, samples);
        assert!(rms > 0.3);
        assert_eq!(receiver.received_packets(), 1);
        receiver.stop();
    }
}
