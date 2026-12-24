use std::io::{self, Read, Write};
use thiserror::Error;

pub const PIPE_NAME_ETW: &str = r"\\.\pipe\DangbeiRemoteSuiteEtw";
pub const PIPE_NAME_CONTROL: &str = r"\\.\pipe\DangbeiRemoteSuiteControl";
pub const PIPE_NAME_OCR: &str = r"\\.\pipe\DangbeiRemoteSuiteOcr";

/// DACL: SY=GA, BA=GA, IU=GRGW. SACL: Medium-IL NO_WRITE_UP so Medium-IL
/// unprivileged clients can write commands without SeSecurityPrivilege.
pub const ETW_PIPE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)S:(ML;;NW;;;ME)";
pub const CONTROL_PIPE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;CO)";

pub const PIPE_MAGIC: [u8; 2] = [0xDB, 0xE7];
pub const PIPE_VERSION: u8 = 1;
pub const HEADER_LEN: usize = 8;
pub const MAX_PAYLOAD_LEN: usize = 4096;

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("invalid pipe frame magic: {0:02x?}")]
    InvalidMagic([u8; 2]),
    #[error("unsupported pipe protocol version: {0}")]
    UnsupportedVersion(u8),
    #[error("unknown message type tag: 0x{0:02x}")]
    UnknownMsgType(u8),
    #[error("unknown command tag: 0x{0:02x}")]
    UnknownCommand(u8),
    #[error("payload length {0} exceeds maximum {MAX_PAYLOAD_LEN}")]
    PayloadTooLarge(usize),
    #[error("invalid payload length {actual} for {kind} (expected {expected})")]
    InvalidPayloadLength {
        kind: &'static str,
        expected: &'static str,
        actual: usize,
    },
    #[error("incomplete frame: need {needed} more bytes")]
    Incomplete { needed: usize },
    #[error("invalid UTF-8 in CommandAck message: {0}")]
    InvalidUtf8(#[from] std::str::Utf8Error),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsgType {
    Voice60 = 0x01,
    Key8 = 0x02,
    Consumer6 = 0x03,
    RawNotify = 0x04,
    TruncatedWarning = 0x05,
    HeartbeatStats = 0x06,
    Command = 0x10,
    CommandAck = 0x11,
}

impl TryFrom<u8> for MsgType {
    type Error = IpcError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x01 => Ok(Self::Voice60),
            0x02 => Ok(Self::Key8),
            0x03 => Ok(Self::Consumer6),
            0x04 => Ok(Self::RawNotify),
            0x05 => Ok(Self::TruncatedWarning),
            0x06 => Ok(Self::HeartbeatStats),
            0x10 => Ok(Self::Command),
            0x11 => Ok(Self::CommandAck),
            other => Err(IpcError::UnknownMsgType(other)),
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    StartCapture = 1,
    StopCapture = 2,
    GetStats = 3,
    Ping = 4,
    Shutdown = 5,
}

impl TryFrom<u8> for Command {
    type Error = IpcError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::StartCapture),
            2 => Ok(Self::StopCapture),
            3 => Ok(Self::GetStats),
            4 => Ok(Self::Ping),
            5 => Ok(Self::Shutdown),
            other => Err(IpcError::UnknownCommand(other)),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeartbeatStats {
    pub voice_frames: u64,
    pub truncated_frames: u64,
    pub key_reports: u64,
    pub events: u64,
    pub capturing: bool,
}

impl HeartbeatStats {
    pub const WIRE_LEN: usize = 33;

    pub fn encode(&self) -> [u8; Self::WIRE_LEN] {
        let mut buf = [0u8; Self::WIRE_LEN];
        buf[0..8].copy_from_slice(&self.voice_frames.to_le_bytes());
        buf[8..16].copy_from_slice(&self.truncated_frames.to_le_bytes());
        buf[16..24].copy_from_slice(&self.key_reports.to_le_bytes());
        buf[24..32].copy_from_slice(&self.events.to_le_bytes());
        buf[32] = u8::from(self.capturing);
        buf
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, IpcError> {
        if bytes.len() != Self::WIRE_LEN {
            return Err(IpcError::InvalidPayloadLength {
                kind: "HeartbeatStats",
                expected: "33",
                actual: bytes.len(),
            });
        }
        Ok(Self {
            voice_frames: u64::from_le_bytes(bytes[0..8].try_into().unwrap()),
            truncated_frames: u64::from_le_bytes(bytes[8..16].try_into().unwrap()),
            key_reports: u64::from_le_bytes(bytes[16..24].try_into().unwrap()),
            events: u64::from_le_bytes(bytes[24..32].try_into().unwrap()),
            capturing: bytes[32] != 0,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandAck {
    pub cmd: Command,
    pub ok: bool,
    pub win32_err: u32,
    pub message: String,
}

impl CommandAck {
    pub fn encode(&self) -> Result<Vec<u8>, IpcError> {
        let msg_bytes = self.message.as_bytes();
        let total = 6 + msg_bytes.len();
        if total > MAX_PAYLOAD_LEN {
            return Err(IpcError::PayloadTooLarge(total));
        }
        let mut out = Vec::with_capacity(total);
        out.push(self.cmd as u8);
        out.push(u8::from(self.ok));
        out.extend_from_slice(&self.win32_err.to_le_bytes());
        out.extend_from_slice(msg_bytes);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, IpcError> {
        if bytes.len() < 6 {
            return Err(IpcError::InvalidPayloadLength {
                kind: "CommandAck",
                expected: ">= 6",
                actual: bytes.len(),
            });
        }
        let cmd = Command::try_from(bytes[0])?;
        let ok = bytes[1] != 0;
        let win32_err = u32::from_le_bytes(bytes[2..6].try_into().unwrap());
        let message = std::str::from_utf8(&bytes[6..])?.to_owned();
        Ok(Self {
            cmd,
            ok,
            win32_err,
            message,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipeMessage {
    Voice60([u8; 60]),
    Key8([u8; 8]),
    Consumer6([u8; 6]),
    RawNotify { handle: u16, payload: Vec<u8> },
    TruncatedWarning,
    HeartbeatStats(HeartbeatStats),
    Command(Command),
    CommandAck(CommandAck),
}

impl PipeMessage {
    pub fn msg_type(&self) -> MsgType {
        match self {
            Self::Voice60(_) => MsgType::Voice60,
            Self::Key8(_) => MsgType::Key8,
            Self::Consumer6(_) => MsgType::Consumer6,
            Self::RawNotify { .. } => MsgType::RawNotify,
            Self::TruncatedWarning => MsgType::TruncatedWarning,
            Self::HeartbeatStats(_) => MsgType::HeartbeatStats,
            Self::Command(_) => MsgType::Command,
            Self::CommandAck(_) => MsgType::CommandAck,
        }
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, IpcError> {
        match self {
            Self::Voice60(b) => Ok(b.to_vec()),
            Self::Key8(b) => Ok(b.to_vec()),
            Self::Consumer6(b) => Ok(b.to_vec()),
            Self::RawNotify { handle, payload } => {
                if !(1..=20).contains(&payload.len()) {
                    return Err(IpcError::InvalidPayloadLength {
                        kind: "RawNotify.payload",
                        expected: "1..=20",
                        actual: payload.len(),
                    });
                }
                let mut out = Vec::with_capacity(2 + payload.len());
                out.extend_from_slice(&handle.to_le_bytes());
                out.extend_from_slice(payload);
                Ok(out)
            }
            Self::TruncatedWarning => Ok(Vec::new()),
            Self::HeartbeatStats(stats) => Ok(stats.encode().to_vec()),
            Self::Command(cmd) => Ok(vec![*cmd as u8]),
            Self::CommandAck(ack) => ack.encode(),
        }
    }

    pub fn decode_payload(msg_type: MsgType, payload: &[u8]) -> Result<Self, IpcError> {
        match msg_type {
            MsgType::Voice60 => {
                let arr: [u8; 60] = payload.try_into().map_err(|_| {
                    IpcError::InvalidPayloadLength {
                        kind: "Voice60",
                        expected: "60",
                        actual: payload.len(),
                    }
                })?;
                Ok(Self::Voice60(arr))
            }
            MsgType::Key8 => {
                let arr: [u8; 8] = payload.try_into().map_err(|_| {
                    IpcError::InvalidPayloadLength {
                        kind: "Key8",
                        expected: "8",
                        actual: payload.len(),
                    }
                })?;
                Ok(Self::Key8(arr))
            }
            MsgType::Consumer6 => {
                let arr: [u8; 6] = payload.try_into().map_err(|_| {
                    IpcError::InvalidPayloadLength {
                        kind: "Consumer6",
                        expected: "6",
                        actual: payload.len(),
                    }
                })?;
                Ok(Self::Consumer6(arr))
            }
            MsgType::RawNotify => {
                if payload.len() < 3 || payload.len() > 22 {
                    return Err(IpcError::InvalidPayloadLength {
                        kind: "RawNotify",
                        expected: "3..=22",
                        actual: payload.len(),
                    });
                }
                let handle = u16::from_le_bytes(payload[0..2].try_into().unwrap());
                Ok(Self::RawNotify {
                    handle,
                    payload: payload[2..].to_vec(),
                })
            }
            MsgType::TruncatedWarning => {
                if !payload.is_empty() {
                    return Err(IpcError::InvalidPayloadLength {
                        kind: "TruncatedWarning",
                        expected: "0",
                        actual: payload.len(),
                    });
                }
                Ok(Self::TruncatedWarning)
            }
            MsgType::HeartbeatStats => Ok(Self::HeartbeatStats(HeartbeatStats::decode(payload)?)),
            MsgType::Command => {
                if payload.len() != 1 {
                    return Err(IpcError::InvalidPayloadLength {
                        kind: "Command",
                        expected: "1",
                        actual: payload.len(),
                    });
                }
                Ok(Self::Command(Command::try_from(payload[0])?))
            }
            MsgType::CommandAck => Ok(Self::CommandAck(CommandAck::decode(payload)?)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeFrame {
    pub seq: u16,
    pub msg: PipeMessage,
}

impl PipeFrame {
    pub fn new(seq: u16, msg: PipeMessage) -> Self {
        Self { seq, msg }
    }

    pub fn encode(&self) -> Result<Vec<u8>, IpcError> {
        let payload = self.msg.encode_payload()?;
        if payload.len() > MAX_PAYLOAD_LEN {
            return Err(IpcError::PayloadTooLarge(payload.len()));
        }
        let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
        out.extend_from_slice(&PIPE_MAGIC);
        out.push(PIPE_VERSION);
        out.push(self.msg.msg_type() as u8);
        out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        out.extend_from_slice(&self.seq.to_le_bytes());
        out.extend_from_slice(&payload);
        Ok(out)
    }

    pub fn decode(buf: &[u8]) -> Result<(Self, usize), IpcError> {
        if buf.len() < HEADER_LEN {
            return Err(IpcError::Incomplete {
                needed: HEADER_LEN - buf.len(),
            });
        }
        let magic = [buf[0], buf[1]];
        if magic != PIPE_MAGIC {
            return Err(IpcError::InvalidMagic(magic));
        }
        let version = buf[2];
        if version != PIPE_VERSION {
            return Err(IpcError::UnsupportedVersion(version));
        }
        let msg_type = MsgType::try_from(buf[3])?;
        let payload_len = u16::from_le_bytes([buf[4], buf[5]]) as usize;
        if payload_len > MAX_PAYLOAD_LEN {
            return Err(IpcError::PayloadTooLarge(payload_len));
        }
        let seq = u16::from_le_bytes([buf[6], buf[7]]);
        let total = HEADER_LEN + payload_len;
        if buf.len() < total {
            return Err(IpcError::Incomplete {
                needed: total - buf.len(),
            });
        }
        let msg = PipeMessage::decode_payload(msg_type, &buf[HEADER_LEN..total])?;
        Ok((Self { seq, msg }, total))
    }

    pub fn write_to<W: Write>(&self, writer: &mut W) -> Result<(), IpcError> {
        let bytes = self.encode()?;
        writer.write_all(&bytes)?;
        Ok(())
    }

    pub fn read_from<R: Read>(reader: &mut R) -> Result<Self, IpcError> {
        let mut hdr = [0u8; HEADER_LEN];
        reader.read_exact(&mut hdr)?;
        if hdr[0..2] != PIPE_MAGIC {
            return Err(IpcError::InvalidMagic([hdr[0], hdr[1]]));
        }
        if hdr[2] != PIPE_VERSION {
            return Err(IpcError::UnsupportedVersion(hdr[2]));
        }
        let msg_type = MsgType::try_from(hdr[3])?;
        let payload_len = u16::from_le_bytes([hdr[4], hdr[5]]) as usize;
        if payload_len > MAX_PAYLOAD_LEN {
            return Err(IpcError::PayloadTooLarge(payload_len));
        }
        let seq = u16::from_le_bytes([hdr[6], hdr[7]]);
        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            reader.read_exact(&mut payload)?;
        }
        let msg = PipeMessage::decode_payload(msg_type, &payload)?;
        Ok(Self { seq, msg })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn roundtrip_all_message_types() {
        let voice = [0x5Au8; 60];
        let key8 = [0x00, 0x00, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00];
        let cc6 = [0x23, 0x02, 0x00, 0x00, 0x00, 0x00];
        let stats = HeartbeatStats {
            voice_frames: 1234,
            truncated_frames: 2,
            key_reports: 45,
            events: 9999,
            capturing: true,
        };
        let ack = CommandAck {
            cmd: Command::StartCapture,
            ok: true,
            win32_err: 0,
            message: "started".to_owned(),
        };

        let frames = vec![
            PipeFrame::new(1, PipeMessage::Voice60(voice)),
            PipeFrame::new(2, PipeMessage::Key8(key8)),
            PipeFrame::new(3, PipeMessage::Consumer6(cc6)),
            PipeFrame::new(
                4,
                PipeMessage::RawNotify {
                    handle: 0x0044,
                    payload: vec![1, 2, 3, 4],
                },
            ),
            PipeFrame::new(5, PipeMessage::TruncatedWarning),
            PipeFrame::new(6, PipeMessage::HeartbeatStats(stats)),
            PipeFrame::new(7, PipeMessage::Command(Command::Ping)),
            PipeFrame::new(65535, PipeMessage::CommandAck(ack)),
        ];

        let mut wire = Vec::new();
        for f in &frames {
            f.write_to(&mut wire).unwrap();
        }

        let mut offset = 0;
        let mut decoded = Vec::new();
        while offset < wire.len() {
            let (frame, used) = PipeFrame::decode(&wire[offset..]).unwrap();
            decoded.push(frame);
            offset += used;
        }
        assert_eq!(decoded, frames);

        let mut cursor = Cursor::new(wire);
        let mut stream_decoded = Vec::new();
        for _ in 0..frames.len() {
            stream_decoded.push(PipeFrame::read_from(&mut cursor).unwrap());
        }
        assert_eq!(stream_decoded, frames);
    }

    #[test]
    fn rejects_corrupt_frames() {
        let err = PipeFrame::decode(&[0x00, 0x00, 1, 1, 0, 0, 0, 0]).unwrap_err();
        assert!(matches!(err, IpcError::InvalidMagic([0x00, 0x00])));

        let err = PipeFrame::decode(&[0xDB, 0xE7, 9, 1, 0, 0, 0, 0]).unwrap_err();
        assert!(matches!(err, IpcError::UnsupportedVersion(9)));

        let err = PipeFrame::decode(&[0xDB, 0xE7, 1, 0xFF, 0, 0, 0, 0]).unwrap_err();
        assert!(matches!(err, IpcError::UnknownMsgType(0xFF)));

        let len_bytes = (MAX_PAYLOAD_LEN as u16 + 1).to_le_bytes();
        let err = PipeFrame::decode(&[0xDB, 0xE7, 1, 0x01, len_bytes[0], len_bytes[1], 0, 0])
            .unwrap_err();
        assert!(matches!(err, IpcError::PayloadTooLarge(_)));

        let err = PipeFrame::decode(&[0xDB, 0xE7, 1]).unwrap_err();
        assert!(matches!(err, IpcError::Incomplete { needed: 5 }));
    }
}
