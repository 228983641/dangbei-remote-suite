use thiserror::Error;

const SBC_SYNCWORD: u8 = 0x9C;
const MSBC_SYNCWORD: u8 = 0xAD;
const SBCDEC_FIXED_EXTRA_BITS: u32 = 2;

const fn ss4(val: u32) -> i32 {
    (val as i32) >> 12
}

const fn ss8(val: u32) -> i32 {
    (val as i32) >> 14
}

const fn sn4(val: u32) -> i32 {
    (val as i32) >> (11 + 1 + SBCDEC_FIXED_EXTRA_BITS)
}

const fn sn8(val: u32) -> i32 {
    (val as i32) >> (11 + 1 + SBCDEC_FIXED_EXTRA_BITS)
}

const SBC_OFFSET4: [[i32; 4]; 4] = [
    [-1, 0, 0, 0],
    [-2, 0, 0, 1],
    [-2, 0, 0, 1],
    [-2, 0, 0, 1],
];

const SBC_OFFSET8: [[i32; 8]; 4] = [
    [-2, 0, 0, 0, 0, 0, 0, 1],
    [-3, 0, 0, 0, 0, 0, 1, 2],
    [-4, 0, 0, 0, 0, 0, 1, 2],
    [-4, 0, 0, 0, 0, 0, 1, 2],
];

const SBC_PROTO_4_40M0: [i32; 20] = [
    ss4(0x00000000), ss4(0xffa6982f), ss4(0xfba93848), ss4(0x0456c7b8),
    ss4(0x005967d1), ss4(0xfffb9ac7), ss4(0xff589157), ss4(0xf9c2a8d8),
    ss4(0x027c1434), ss4(0x0019118b), ss4(0xfff3c74c), ss4(0xff137330),
    ss4(0xf81b8d70), ss4(0x00ec1b8b), ss4(0xfff0b71a), ss4(0xffe99b00),
    ss4(0xfef84470), ss4(0xf6fb4370), ss4(0xffcdc351), ss4(0xffe01dc7),
];

const SBC_PROTO_4_40M1: [i32; 20] = [
    ss4(0xffe090ce), ss4(0xff2c0475), ss4(0xf694f800), ss4(0xff2c0475),
    ss4(0xffe090ce), ss4(0xffe01dc7), ss4(0xffcdc351), ss4(0xf6fb4370),
    ss4(0xfef84470), ss4(0xffe99b00), ss4(0xfff0b71a), ss4(0x00ec1b8b),
    ss4(0xf81b8d70), ss4(0xff137330), ss4(0xfff3c74c), ss4(0x0019118b),
    ss4(0x027c1434), ss4(0xf9c2a8d8), ss4(0xff589157), ss4(0xfffb9ac7),
];

const SBC_PROTO_8_80M0: [i32; 40] = [
    ss8(0x00000000), ss8(0xfe8d1970), ss8(0xee979f00), ss8(0x11686100),
    ss8(0x0172e690), ss8(0xfff5bd1a), ss8(0xfdf1c8d4), ss8(0xeac182c0),
    ss8(0x0d9daee0), ss8(0x00e530da), ss8(0xffe9811d), ss8(0xfd52986c),
    ss8(0xe7054ca0), ss8(0x0a00d410), ss8(0x006c1de4), ss8(0xffdba705),
    ss8(0xfcbc98e8), ss8(0xe3889d20), ss8(0x06af2308), ss8(0x000bb7db),
    ss8(0xffca00ed), ss8(0xfc3fbb68), ss8(0xe071bc00), ss8(0x03bf7948),
    ss8(0xffc4e05c), ss8(0xffb54b3b), ss8(0xfbedadc0), ss8(0xdde26200),
    ss8(0x0142291c), ss8(0xff960e94), ss8(0xff9f3e17), ss8(0xfbd8f358),
    ss8(0xdbf79400), ss8(0xff405e01), ss8(0xff7d4914), ss8(0xff8b1a31),
    ss8(0xfc1417b8), ss8(0xdac7bb40), ss8(0xfdbb828c), ss8(0xff762170),
];

const SBC_PROTO_8_80M1: [i32; 40] = [
    ss8(0xff7c272c), ss8(0xfcb02620), ss8(0xda612700), ss8(0xfcb02620),
    ss8(0xff7c272c), ss8(0xff762170), ss8(0xfdbb828c), ss8(0xdac7bb40),
    ss8(0xfc1417b8), ss8(0xff8b1a31), ss8(0xff7d4914), ss8(0xff405e01),
    ss8(0xdbf79400), ss8(0xfbd8f358), ss8(0xff9f3e17), ss8(0xff960e94),
    ss8(0x0142291c), ss8(0xdde26200), ss8(0xfbedadc0), ss8(0xffb54b3b),
    ss8(0xffc4e05c), ss8(0x03bf7948), ss8(0xe071bc00), ss8(0xfc3fbb68),
    ss8(0xffca00ed), ss8(0x000bb7db), ss8(0x06af2308), ss8(0xe3889d20),
    ss8(0xfcbc98e8), ss8(0xffdba705), ss8(0x006c1de4), ss8(0x0a00d410),
    ss8(0xe7054ca0), ss8(0xfd52986c), ss8(0xffe9811d), ss8(0x00e530da),
    ss8(0x0d9daee0), ss8(0xeac182c0), ss8(0xfdf1c8d4), ss8(0xfff5bd1a),
];

const SYNMATRIX4: [[i32; 4]; 8] = [
    [sn4(0x05a82798), sn4(0xfa57d868), sn4(0xfa57d868), sn4(0x05a82798)],
    [sn4(0x030fbc54), sn4(0xf89be510), sn4(0x07641af0), sn4(0xfcf043ac)],
    [sn4(0x00000000), sn4(0x00000000), sn4(0x00000000), sn4(0x00000000)],
    [sn4(0xfcf043ac), sn4(0x07641af0), sn4(0xf89be510), sn4(0x030fbc54)],
    [sn4(0xfa57d868), sn4(0x05a82798), sn4(0x05a82798), sn4(0xfa57d868)],
    [sn4(0xf89be510), sn4(0xfcf043ac), sn4(0x030fbc54), sn4(0x07641af0)],
    [sn4(0xf8000000), sn4(0xf8000000), sn4(0xf8000000), sn4(0xf8000000)],
    [sn4(0xf89be510), sn4(0xfcf043ac), sn4(0x030fbc54), sn4(0x07641af0)],
];

const SYNMATRIX8: [[i32; 8]; 16] = [
    [sn8(0x05a82798), sn8(0xfa57d868), sn8(0xfa57d868), sn8(0x05a82798),
     sn8(0x05a82798), sn8(0xfa57d868), sn8(0xfa57d868), sn8(0x05a82798)],
    [sn8(0x0471ced0), sn8(0xf8275a10), sn8(0x018f8b84), sn8(0x06a6d988),
     sn8(0xf9592678), sn8(0xfe70747c), sn8(0x07d8a5f0), sn8(0xfb8e3130)],
    [sn8(0x030fbc54), sn8(0xf89be510), sn8(0x07641af0), sn8(0xfcf043ac),
     sn8(0xfcf043ac), sn8(0x07641af0), sn8(0xf89be510), sn8(0x030fbc54)],
    [sn8(0x018f8b84), sn8(0xfb8e3130), sn8(0x06a6d988), sn8(0xf8275a10),
     sn8(0x07d8a5f0), sn8(0xf9592678), sn8(0x0471ced0), sn8(0xfe70747c)],
    [sn8(0x00000000), sn8(0x00000000), sn8(0x00000000), sn8(0x00000000),
     sn8(0x00000000), sn8(0x00000000), sn8(0x00000000), sn8(0x00000000)],
    [sn8(0xfe70747c), sn8(0x0471ced0), sn8(0xf9592678), sn8(0x07d8a5f0),
     sn8(0xf8275a10), sn8(0x06a6d988), sn8(0xfb8e3130), sn8(0x018f8b84)],
    [sn8(0xfcf043ac), sn8(0x07641af0), sn8(0xf89be510), sn8(0x030fbc54),
     sn8(0x030fbc54), sn8(0xf89be510), sn8(0x07641af0), sn8(0xfcf043ac)],
    [sn8(0xfb8e3130), sn8(0x07d8a5f0), sn8(0xfe70747c), sn8(0xf9592678),
     sn8(0x06a6d988), sn8(0x018f8b84), sn8(0xf8275a10), sn8(0x0471ced0)],
    [sn8(0xfa57d868), sn8(0x05a82798), sn8(0x05a82798), sn8(0xfa57d868),
     sn8(0xfa57d868), sn8(0x05a82798), sn8(0x05a82798), sn8(0xfa57d868)],
    [sn8(0xf9592678), sn8(0x018f8b84), sn8(0x07d8a5f0), sn8(0x0471ced0),
     sn8(0xfb8e3130), sn8(0xf8275a10), sn8(0xfe70747c), sn8(0x06a6d988)],
    [sn8(0xf89be510), sn8(0xfcf043ac), sn8(0x030fbc54), sn8(0x07641af0),
     sn8(0x07641af0), sn8(0x030fbc54), sn8(0xfcf043ac), sn8(0xf89be510)],
    [sn8(0xf8275a10), sn8(0xf9592678), sn8(0xfb8e3130), sn8(0xfe70747c),
     sn8(0x018f8b84), sn8(0x0471ced0), sn8(0x06a6d988), sn8(0x07d8a5f0)],
    [sn8(0xf8000000), sn8(0xf8000000), sn8(0xf8000000), sn8(0xf8000000),
     sn8(0xf8000000), sn8(0xf8000000), sn8(0xf8000000), sn8(0xf8000000)],
    [sn8(0xf8275a10), sn8(0xf9592678), sn8(0xfb8e3130), sn8(0xfe70747c),
     sn8(0x018f8b84), sn8(0x0471ced0), sn8(0x06a6d988), sn8(0x07d8a5f0)],
    [sn8(0xf89be510), sn8(0xfcf043ac), sn8(0x030fbc54), sn8(0x07641af0),
     sn8(0x07641af0), sn8(0x030fbc54), sn8(0xfcf043ac), sn8(0xf89be510)],
    [sn8(0xf9592678), sn8(0x018f8b84), sn8(0x07d8a5f0), sn8(0x0471ced0),
     sn8(0xfb8e3130), sn8(0xf8275a10), sn8(0xfe70747c), sn8(0x06a6d988)],
];

const fn build_crc8_table() -> [u8; 256] {
    let mut tbl = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u8;
        let mut b = 0;
        while b < 8 {
            if (crc & 0x80) != 0 {
                crc = (crc << 1) ^ 0x1D;
            } else {
                crc <<= 1;
            }
            b += 1;
        }
        tbl[i] = crc;
        i += 1;
    }
    tbl
}

const CRC8_TABLE: [u8; 256] = build_crc8_table();

pub fn sbc_crc8(data: &[u8]) -> u8 {
    let mut crc = 0x0F_u8;
    for &b in data {
        crc = CRC8_TABLE[(crc ^ b) as usize];
    }
    crc
}

fn sbc_crc8_bits(data: &[u8], bit_len: usize) -> u8 {
    let byte_len = bit_len >> 3;
    let rem_bits = bit_len & 7;
    let mut crc = sbc_crc8(&data[..byte_len]);
    if rem_bits > 0 {
        let mut bits = data[byte_len];
        for _ in 0..rem_bits {
            let mask = ((bits ^ crc) as i8) >> 7;
            crc = (crc << 1) ^ ((mask as u8) & 0x1D);
            bits <<= 1;
        }
    }
    crc
}

#[derive(Debug, Error)]
pub enum SbcError {
    #[error("SBC frame too short")]
    Truncated,
    #[error("invalid SBC sync byte: 0x{0:02x}")]
    BadSync(u8),
    #[error("SBC CRC8 mismatch: expected 0x{expected:02x}, got 0x{actual:02x}")]
    BadCrc { expected: u8, actual: u8 },
    #[error("SBC bitpool out of bounds: {0}")]
    BadBitpool(u8),
    #[error("output PCM buffer too small: needed {needed}, got {actual}")]
    BufferTooSmall { needed: usize, actual: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelMode {
    Mono = 0,
    DualChannel = 1,
    Stereo = 2,
    JointStereo = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocationMethod {
    Loudness = 0,
    Snr = 1,
}

#[derive(Debug, Clone, Copy)]
pub struct SbcFrameHeader {
    pub frequency_code: u8,
    pub blocks: usize,
    pub mode: ChannelMode,
    pub channels: usize,
    pub allocation: AllocationMethod,
    pub subbands: usize,
    pub bitpool: u8,
}

impl SbcFrameHeader {
    pub fn sample_rate_hz(&self) -> u32 {
        match self.frequency_code {
            0 => 16000,
            1 => 32000,
            2 => 44100,
            _ => 48000,
        }
    }
}

/// Clean-room pure-Rust fixed-point SBC decoder matching FFmpeg `libavcodec/sbcdec.c`.
#[derive(Debug, Clone)]
pub struct SbcDecoder {
    v: [[i32; 170]; 2],
    offset: [[i32; 16]; 2],
}

impl Default for SbcDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl SbcDecoder {
    pub fn new() -> Self {
        let mut dec = Self {
            v: [[0; 170]; 2],
            offset: [[0; 16]; 2],
        };
        dec.reset();
        dec
    }

    pub fn reset(&mut self) {
        self.v = [[0; 170]; 2];
        for ch in 0..2 {
            for i in 0..16 {
                self.offset[ch][i] = (10 * i + 10) as i32;
            }
        }
    }

    /// Decodes a single SBC frame into `pcm_out` (interleaved by channel, or mono `blocks * subbands` samples).
    /// Returns `(header, consumed_bytes, samples_per_channel)`.
    pub fn decode_frame(
        &mut self,
        data: &[u8],
        pcm_out: &mut [i16],
    ) -> Result<(SbcFrameHeader, usize, usize), SbcError> {
        if data.len() < 4 {
            return Err(SbcError::Truncated);
        }

        let hdr = if data[0] == MSBC_SYNCWORD {
            if data[1] != 0 || data[2] != 0 {
                return Err(SbcError::BadSync(data[0]));
            }
            SbcFrameHeader {
                frequency_code: 0,
                blocks: 15,
                mode: ChannelMode::Mono,
                channels: 1,
                allocation: AllocationMethod::Loudness,
                subbands: 8,
                bitpool: 26,
            }
        } else if data[0] == SBC_SYNCWORD {
            let frequency_code = (data[1] >> 6) & 0x03;
            let blocks = 4 * (((data[1] >> 4) & 0x03) as usize) + 4;
            let mode = match (data[1] >> 2) & 0x03 {
                0 => ChannelMode::Mono,
                1 => ChannelMode::DualChannel,
                2 => ChannelMode::Stereo,
                _ => ChannelMode::JointStereo,
            };
            let channels = if mode == ChannelMode::Mono { 1 } else { 2 };
            let allocation = if ((data[1] >> 1) & 0x01) == 0 {
                AllocationMethod::Loudness
            } else {
                AllocationMethod::Snr
            };
            let subbands = if (data[1] & 0x01) != 0 { 8 } else { 4 };
            let bitpool = data[2];

            match mode {
                ChannelMode::Mono | ChannelMode::DualChannel => {
                    if usize::from(bitpool) > 16 * subbands {
                        return Err(SbcError::BadBitpool(bitpool));
                    }
                }
                ChannelMode::Stereo | ChannelMode::JointStereo => {
                    if usize::from(bitpool) > 32 * subbands {
                        return Err(SbcError::BadBitpool(bitpool));
                    }
                }
            }

            SbcFrameHeader {
                frequency_code,
                blocks,
                mode,
                channels,
                allocation,
                subbands,
                bitpool,
            }
        } else {
            return Err(SbcError::BadSync(data[0]));
        };

        let mut consumed: usize = 32;
        let mut crc_header = [0u8; 11];
        crc_header[0] = data[1];
        crc_header[1] = data[2];
        let mut crc_pos: usize = 16;

        let mut joint: u8 = 0;
        if hdr.mode == ChannelMode::JointStereo {
            if data.len() * 8 < consumed + hdr.subbands {
                return Err(SbcError::Truncated);
            }
            for sb in 0..(hdr.subbands - 1) {
                joint |= ((data[4] >> (7 - sb)) & 0x01) << sb;
            }
            crc_header[crc_pos / 8] = if hdr.subbands == 4 {
                data[4] & 0xF0
            } else {
                data[4]
            };
            consumed += hdr.subbands;
            crc_pos += hdr.subbands;
        }

        if data.len() * 8 < consumed + 4 * hdr.subbands * hdr.channels {
            return Err(SbcError::Truncated);
        }

        let mut scale_factor = [[0u32; 8]; 2];
        for ch in 0..hdr.channels {
            for sb in 0..hdr.subbands {
                let sf = (data[consumed >> 3] >> (4 - (consumed & 0x7))) & 0x0F;
                scale_factor[ch][sb] = u32::from(sf);
                crc_header[crc_pos >> 3] |= sf << (4 - (crc_pos & 0x7));
                consumed += 4;
                crc_pos += 4;
            }
        }

        let expected_crc = sbc_crc8_bits(&crc_header, crc_pos);
        if data[3] != expected_crc {
            return Err(SbcError::BadCrc {
                expected: expected_crc,
                actual: data[3],
            });
        }

        let mut bits = [[0i32; 8]; 2];
        calculate_bits(&hdr, &scale_factor, &mut bits);

        let mut levels = [[0u32; 8]; 2];
        for ch in 0..hdr.channels {
            for sb in 0..hdr.subbands {
                levels[ch][sb] = (1u32 << bits[ch][sb]) - 1;
            }
        }

        let mut sb_sample = [[[0i32; 8]; 2]; 16];
        for blk in 0..hdr.blocks {
            for ch in 0..hdr.channels {
                for sb in 0..hdr.subbands {
                    if levels[ch][sb] == 0 {
                        sb_sample[blk][ch][sb] = 0;
                        continue;
                    }

                    let shift = scale_factor[ch][sb] + 1 + SBCDEC_FIXED_EXTRA_BITS;
                    let nbits = bits[ch][sb] as usize;
                    let mut audio_sample: u32 = 0;
                    for bit in 0..nbits {
                        if consumed >= data.len() * 8 {
                            return Err(SbcError::Truncated);
                        }
                        if ((data[consumed >> 3] >> (7 - (consumed & 0x7))) & 0x01) != 0 {
                            audio_sample |= 1u32 << (nbits - bit - 1);
                        }
                        consumed += 1;
                    }

                    let num = ((u64::from(audio_sample) << 1) | 1) << shift;
                    let q = (num / u64::from(levels[ch][sb])) as i32;
                    sb_sample[blk][ch][sb] = q.wrapping_sub(1i32 << shift);
                }
            }
        }

        if hdr.mode == ChannelMode::JointStereo {
            for blk in 0..hdr.blocks {
                for sb in 0..hdr.subbands {
                    if (joint & (1u8 << sb)) != 0 {
                        let tmp = sb_sample[blk][0][sb].wrapping_add(sb_sample[blk][1][sb]);
                        sb_sample[blk][1][sb] =
                            sb_sample[blk][0][sb].wrapping_sub(sb_sample[blk][1][sb]);
                        sb_sample[blk][0][sb] = tmp;
                    }
                }
            }
        }

        if (consumed & 0x7) != 0 {
            consumed += 8 - (consumed & 0x7);
        }

        let samples_per_ch = hdr.blocks * hdr.subbands;
        let needed = samples_per_ch * hdr.channels;
        if pcm_out.len() < needed {
            return Err(SbcError::BufferTooSmall {
                needed,
                actual: pcm_out.len(),
            });
        }

        match hdr.subbands {
            4 => {
                for ch in 0..hdr.channels {
                    for blk in 0..hdr.blocks {
                        let base = if hdr.channels == 1 {
                            blk * 4
                        } else {
                            blk * 4 * hdr.channels
                        };
                        synthesize_four(
                            &mut self.v[ch],
                            &mut self.offset[ch],
                            &sb_sample[blk][ch],
                            pcm_out,
                            base,
                            hdr.channels,
                            ch,
                        );
                    }
                }
            }
            8 => {
                for ch in 0..hdr.channels {
                    for blk in 0..hdr.blocks {
                        let base = blk * 8 * hdr.channels;
                        synthesize_eight(
                            &mut self.v[ch],
                            &mut self.offset[ch],
                            &sb_sample[blk][ch],
                            pcm_out,
                            base,
                            hdr.channels,
                            ch,
                        );
                    }
                }
            }
            _ => unreachable!(),
        }

        Ok((hdr, consumed >> 3, samples_per_ch))
    }
}

fn calculate_bits(hdr: &SbcFrameHeader, scale_factor: &[[u32; 8]; 2], bits: &mut [[i32; 8]; 2]) {
    let subbands = hdr.subbands;
    let sf = usize::from(hdr.frequency_code);
    let bitpool = i32::from(hdr.bitpool);

    if hdr.mode == ChannelMode::Mono || hdr.mode == ChannelMode::DualChannel {
        for ch in 0..hdr.channels {
            let mut bitneed = [0i32; 8];
            let mut max_bitneed = 0i32;
            if hdr.allocation == AllocationMethod::Snr {
                for sb in 0..subbands {
                    bitneed[sb] = scale_factor[ch][sb] as i32;
                    if bitneed[sb] > max_bitneed {
                        max_bitneed = bitneed[sb];
                    }
                }
            } else {
                for sb in 0..subbands {
                    if scale_factor[ch][sb] == 0 {
                        bitneed[sb] = -5;
                    } else {
                        let loudness = if subbands == 4 {
                            scale_factor[ch][sb] as i32 - SBC_OFFSET4[sf][sb]
                        } else {
                            scale_factor[ch][sb] as i32 - SBC_OFFSET8[sf][sb]
                        };
                        bitneed[sb] = if loudness > 0 { loudness / 2 } else { loudness };
                    }
                    if bitneed[sb] > max_bitneed {
                        max_bitneed = bitneed[sb];
                    }
                }
            }

            let mut bitcount = 0i32;
            let mut slicecount = 0i32;
            let mut bitslice = max_bitneed + 1;
            loop {
                bitslice -= 1;
                bitcount += slicecount;
                slicecount = 0;
                for sb in 0..subbands {
                    if bitneed[sb] > bitslice + 1 && bitneed[sb] < bitslice + 16 {
                        slicecount += 1;
                    } else if bitneed[sb] == bitslice + 1 {
                        slicecount += 2;
                    }
                }
                if bitcount + slicecount >= bitpool {
                    break;
                }
            }

            if bitcount + slicecount == bitpool {
                bitcount += slicecount;
                bitslice -= 1;
            }

            for sb in 0..subbands {
                if bitneed[sb] < bitslice + 2 {
                    bits[ch][sb] = 0;
                } else {
                    bits[ch][sb] = (bitneed[sb] - bitslice).min(16);
                }
            }

            let mut sb = 0;
            while bitcount < bitpool && sb < subbands {
                if bits[ch][sb] >= 2 && bits[ch][sb] < 16 {
                    bits[ch][sb] += 1;
                    bitcount += 1;
                } else if bitneed[sb] == bitslice + 1 && bitpool > bitcount + 1 {
                    bits[ch][sb] = 2;
                    bitcount += 2;
                }
                sb += 1;
            }

            let mut sb = 0;
            while bitcount < bitpool && sb < subbands {
                if bits[ch][sb] < 16 {
                    bits[ch][sb] += 1;
                    bitcount += 1;
                }
                sb += 1;
            }
        }
    } else {
        let mut bitneed = [[0i32; 8]; 2];
        let mut max_bitneed = 0i32;
        if hdr.allocation == AllocationMethod::Snr {
            for ch in 0..2 {
                for sb in 0..subbands {
                    bitneed[ch][sb] = scale_factor[ch][sb] as i32;
                    if bitneed[ch][sb] > max_bitneed {
                        max_bitneed = bitneed[ch][sb];
                    }
                }
            }
        } else {
            for ch in 0..2 {
                for sb in 0..subbands {
                    if scale_factor[ch][sb] == 0 {
                        bitneed[ch][sb] = -5;
                    } else {
                        let loudness = if subbands == 4 {
                            scale_factor[ch][sb] as i32 - SBC_OFFSET4[sf][sb]
                        } else {
                            scale_factor[ch][sb] as i32 - SBC_OFFSET8[sf][sb]
                        };
                        bitneed[ch][sb] = if loudness > 0 { loudness / 2 } else { loudness };
                    }
                    if bitneed[ch][sb] > max_bitneed {
                        max_bitneed = bitneed[ch][sb];
                    }
                }
            }
        }

        let mut bitcount = 0i32;
        let mut slicecount = 0i32;
        let mut bitslice = max_bitneed + 1;
        loop {
            bitslice -= 1;
            bitcount += slicecount;
            slicecount = 0;
            for ch in 0..2 {
                for sb in 0..subbands {
                    if bitneed[ch][sb] > bitslice + 1 && bitneed[ch][sb] < bitslice + 16 {
                        slicecount += 1;
                    } else if bitneed[ch][sb] == bitslice + 1 {
                        slicecount += 2;
                    }
                }
            }
            if bitcount + slicecount >= bitpool {
                break;
            }
        }

        if bitcount + slicecount == bitpool {
            bitcount += slicecount;
            bitslice -= 1;
        }

        for ch in 0..2 {
            for sb in 0..subbands {
                if bitneed[ch][sb] < bitslice + 2 {
                    bits[ch][sb] = 0;
                } else {
                    bits[ch][sb] = (bitneed[ch][sb] - bitslice).min(16);
                }
            }
        }

        let mut ch = 0usize;
        let mut sb = 0usize;
        while bitcount < bitpool {
            if bits[ch][sb] >= 2 && bits[ch][sb] < 16 {
                bits[ch][sb] += 1;
                bitcount += 1;
            } else if bitneed[ch][sb] == bitslice + 1 && bitpool > bitcount + 1 {
                bits[ch][sb] = 2;
                bitcount += 2;
            }
            if ch == 1 {
                ch = 0;
                sb += 1;
                if sb >= subbands {
                    break;
                }
            } else {
                ch = 1;
            }
        }

        let mut ch = 0usize;
        let mut sb = 0usize;
        while bitcount < bitpool {
            if bits[ch][sb] < 16 {
                bits[ch][sb] += 1;
                bitcount += 1;
            }
            if ch == 1 {
                ch = 0;
                sb += 1;
                if sb >= subbands {
                    break;
                }
            } else {
                ch = 1;
            }
        }
    }
}

fn synthesize_four(
    v: &mut [i32; 170],
    offset: &mut [i32; 16],
    sb_sample: &[i32; 8],
    pcm_out: &mut [i16],
    base: usize,
    channels: usize,
    ch: usize,
) {
    for i in 0..8 {
        offset[i] -= 1;
        if offset[i] < 0 {
            offset[i] = 79;
            v.copy_within(0..9, 80);
        }
        let acc = SYNMATRIX4[i][0]
            .wrapping_mul(sb_sample[0])
            .wrapping_add(SYNMATRIX4[i][1].wrapping_mul(sb_sample[1]))
            .wrapping_add(SYNMATRIX4[i][2].wrapping_mul(sb_sample[2]))
            .wrapping_add(SYNMATRIX4[i][3].wrapping_mul(sb_sample[3]));
        v[offset[i] as usize] = acc >> 15;
    }

    for i in 0..4 {
        let idx = i * 5;
        let k = (i + 4) & 0x0F;
        let oi = offset[i] as usize;
        let ok = offset[k] as usize;
        let acc = v[oi + 0]
            .wrapping_mul(SBC_PROTO_4_40M0[idx + 0])
            .wrapping_add(v[ok + 1].wrapping_mul(SBC_PROTO_4_40M1[idx + 0]))
            .wrapping_add(v[oi + 2].wrapping_mul(SBC_PROTO_4_40M0[idx + 1]))
            .wrapping_add(v[ok + 3].wrapping_mul(SBC_PROTO_4_40M1[idx + 1]))
            .wrapping_add(v[oi + 4].wrapping_mul(SBC_PROTO_4_40M0[idx + 2]))
            .wrapping_add(v[ok + 5].wrapping_mul(SBC_PROTO_4_40M1[idx + 2]))
            .wrapping_add(v[oi + 6].wrapping_mul(SBC_PROTO_4_40M0[idx + 3]))
            .wrapping_add(v[ok + 7].wrapping_mul(SBC_PROTO_4_40M1[idx + 3]))
            .wrapping_add(v[oi + 8].wrapping_mul(SBC_PROTO_4_40M0[idx + 4]))
            .wrapping_add(v[ok + 9].wrapping_mul(SBC_PROTO_4_40M1[idx + 4]));
        let sample = (acc >> 15).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        pcm_out[base + i * channels + ch] = sample;
    }
}

fn synthesize_eight(
    v: &mut [i32; 170],
    offset: &mut [i32; 16],
    sb_sample: &[i32; 8],
    pcm_out: &mut [i16],
    base: usize,
    channels: usize,
    ch: usize,
) {
    for i in 0..16 {
        offset[i] -= 1;
        if offset[i] < 0 {
            offset[i] = 159;
            v.copy_within(0..9, 160);
        }
        let acc = SYNMATRIX8[i][0]
            .wrapping_mul(sb_sample[0])
            .wrapping_add(SYNMATRIX8[i][1].wrapping_mul(sb_sample[1]))
            .wrapping_add(SYNMATRIX8[i][2].wrapping_mul(sb_sample[2]))
            .wrapping_add(SYNMATRIX8[i][3].wrapping_mul(sb_sample[3]))
            .wrapping_add(SYNMATRIX8[i][4].wrapping_mul(sb_sample[4]))
            .wrapping_add(SYNMATRIX8[i][5].wrapping_mul(sb_sample[5]))
            .wrapping_add(SYNMATRIX8[i][6].wrapping_mul(sb_sample[6]))
            .wrapping_add(SYNMATRIX8[i][7].wrapping_mul(sb_sample[7]));
        v[offset[i] as usize] = acc >> 15;
    }

    for i in 0..8 {
        let idx = i * 5;
        let k = (i + 8) & 0x0F;
        let oi = offset[i] as usize;
        let ok = offset[k] as usize;
        let acc = v[oi + 0]
            .wrapping_mul(SBC_PROTO_8_80M0[idx + 0])
            .wrapping_add(v[ok + 1].wrapping_mul(SBC_PROTO_8_80M1[idx + 0]))
            .wrapping_add(v[oi + 2].wrapping_mul(SBC_PROTO_8_80M0[idx + 1]))
            .wrapping_add(v[ok + 3].wrapping_mul(SBC_PROTO_8_80M1[idx + 1]))
            .wrapping_add(v[oi + 4].wrapping_mul(SBC_PROTO_8_80M0[idx + 2]))
            .wrapping_add(v[ok + 5].wrapping_mul(SBC_PROTO_8_80M1[idx + 2]))
            .wrapping_add(v[oi + 6].wrapping_mul(SBC_PROTO_8_80M0[idx + 3]))
            .wrapping_add(v[ok + 7].wrapping_mul(SBC_PROTO_8_80M1[idx + 3]))
            .wrapping_add(v[oi + 8].wrapping_mul(SBC_PROTO_8_80M0[idx + 4]))
            .wrapping_add(v[ok + 9].wrapping_mul(SBC_PROTO_8_80M1[idx + 4]));
        let sample = (acc >> 15).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        pcm_out[base + i * channels + ch] = sample;
    }
}
