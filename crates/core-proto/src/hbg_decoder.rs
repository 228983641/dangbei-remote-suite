use crate::sbc::{sbc_crc8, SbcDecoder};

pub const PERM_20: [usize; 20] = [
    0, 12, 13, 3, 4, 9, 10, 11, 16, 17, 18, 19, 5, 6, 14, 15, 1, 2, 7, 8,
];
pub const HBG_KEY: u8 = 0x32;
pub const SAMPLES_PER_FRAME: usize = 128;

pub fn decrypt_block20(buf: &[u8; 20], key: u8) -> [u8; 20] {
    let mut tmp = *buf;
    for r3 in (1..=19).rev() {
        let i_cur = PERM_20[r3];
        let i_prv = PERM_20[r3 - 1];
        tmp[i_cur] = (tmp[i_cur].wrapping_add(tmp[i_prv])) ^ ((r3 as u8) ^ key);
    }
    tmp[0] = (tmp[0].wrapping_sub(0x3E)) ^ key;
    tmp
}

pub fn frame60_to_sbc(frame60: &[u8; 60]) -> [u8; 64] {
    let b0 = decrypt_block20(frame60[0..20].try_into().unwrap(), HBG_KEY);
    let b1 = decrypt_block20(frame60[20..40].try_into().unwrap(), HBG_KEY);
    let b2 = decrypt_block20(frame60[40..60].try_into().unwrap(), HBG_KEY);

    let crc = sbc_crc8(&[0x31, 0x1C, b0[0], b0[1], b0[2], b0[3]]);

    let mut out = [0u8; 64];
    out[0] = 0x9C;
    out[1] = 0x31;
    out[2] = 0x1C;
    out[3] = crc;
    out[4..24].copy_from_slice(&b0);
    out[24..44].copy_from_slice(&b1);
    out[44..64].copy_from_slice(&b2);
    out
}

#[derive(Debug, Clone)]
pub struct StreamingHbgDecoder {
    gain_db: f32,
    gain_linear: f32,
    sbc: SbcDecoder,
}

impl Default for StreamingHbgDecoder {
    fn default() -> Self {
        Self::new(14.0)
    }
}

impl StreamingHbgDecoder {
    pub fn new(gain_db: f32) -> Self {
        let gain_linear = 10.0_f64.powf(f64::from(gain_db) / 20.0) as f32;
        Self {
            gain_db,
            gain_linear,
            sbc: SbcDecoder::new(),
        }
    }

    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    pub fn set_gain_db(&mut self, gain_db: f32) {
        self.gain_db = gain_db;
        self.gain_linear = 10.0_f64.powf(f64::from(gain_db) / 20.0) as f32;
    }

    pub fn reset(&mut self) {
        self.sbc.reset();
    }

    /// Decodes one 60-byte HBG voice frame into `(128 i16 PCM samples, rms_level in 0..1)`.
    pub fn decode_frame60(&mut self, frame60: &[u8; 60]) -> ([i16; SAMPLES_PER_FRAME], f32) {
        let sbc_pkt = frame60_to_sbc(frame60);
        self.decode_sbc(&sbc_pkt)
    }

    /// Decodes one standard SBC packet into `(128 i16 PCM samples, rms_level in 0..1)`.
    /// On sync/CRC/format errors, resets internal decoder state and returns silence.
    pub fn decode_sbc(&mut self, sbc_pkt: &[u8]) -> ([i16; SAMPLES_PER_FRAME], f32) {
        let mut raw_pcm = [0i16; SAMPLES_PER_FRAME];
        let Ok((hdr, _, samples_per_ch)) = self.sbc.decode_frame(sbc_pkt, &mut raw_pcm) else {
            self.reset();
            return ([0i16; SAMPLES_PER_FRAME], 0.0);
        };
        if hdr.channels != 1 || samples_per_ch != SAMPLES_PER_FRAME {
            self.reset();
            return ([0i16; SAMPLES_PER_FRAME], 0.0);
        }

        let mut out = [0i16; SAMPLES_PER_FRAME];
        let mut sum_sq = 0.0_f64;
        if (self.gain_linear - 1.0).abs() > f32::EPSILON {
            for (dst, &src) in out.iter_mut().zip(raw_pcm.iter()) {
                let scaled = (f32::from(src) * self.gain_linear).clamp(-32768.0, 32767.0);
                let s = scaled as i16;
                *dst = s;
                let sf = f64::from(scaled);
                sum_sq += sf * sf;
            }
        } else {
            for (dst, &src) in out.iter_mut().zip(raw_pcm.iter()) {
                *dst = src;
                let sf = f64::from(src);
                sum_sq += sf * sf;
            }
        }

        let rms = ((sum_sq / SAMPLES_PER_FRAME as f64).sqrt() / 32768.0) as f32;
        (out, rms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_sbc_resets_state_and_returns_silence() {
        let mut dec = StreamingHbgDecoder::new(14.0);
        let non_zero = [0x5Au8; 60];
        let (pcm1, rms1) = dec.decode_frame60(&non_zero);
        assert!(rms1 > 0.0);
        assert!(pcm1.iter().any(|&s| s != 0));

        // Corrupt sync word -> resets decoder and emits silence
        let mut bad_sbc = frame60_to_sbc(&non_zero);
        bad_sbc[0] = 0x00;
        let (pcm_bad, rms_bad) = dec.decode_sbc(&bad_sbc);
        assert_eq!(pcm_bad, [0i16; SAMPLES_PER_FRAME]);
        assert_eq!(rms_bad, 0.0);

        // Next frame should decode identically to a freshly reset decoder
        let (pcm_after_reset, _) = dec.decode_frame60(&non_zero);
        assert_eq!(pcm_after_reset, pcm1);
    }
}
