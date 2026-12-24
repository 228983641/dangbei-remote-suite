/// Linear resampler from 16 kHz mono `i16` to `target_rate` Hz mono `i16`,
/// matching `_resample_linear` in `dangbei-remote-mic/src/audio_sink.py`.
pub fn resample_linear_16k(samples_16k: &[i16], target_rate: u32) -> Vec<i16> {
    if target_rate == 16_000 || samples_16k.is_empty() {
        return samples_16k.to_vec();
    }
    let n_in = samples_16k.len();
    let n_out = ((n_in as f64 * target_rate as f64) / 16_000.0)
        .round()
        .max(1.0) as usize;

    let mut out = Vec::with_capacity(n_out);
    let max_idx = n_in - 1;
    for i in 0..n_out {
        // Matches np.linspace(0, 1, n_out, endpoint=False) mapped against
        // np.linspace(0, 1, n_in, endpoint=False): pos = (i / n_out) * n_in.
        let pos = (i as f64 * n_in as f64) / (n_out as f64);
        let idx = (pos.floor() as usize).min(max_idx);
        let val = if idx >= max_idx {
            f32::from(samples_16k[max_idx])
        } else {
            let frac = (pos - idx as f64) as f32;
            let s0 = f32::from(samples_16k[idx]);
            let s1 = f32::from(samples_16k[idx + 1]);
            s0 + (s1 - s0) * frac
        };
        out.push(val.clamp(-32768.0, 32767.0) as i16);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_at_16k_and_empty_input() {
        assert!(resample_linear_16k(&[], 48_000).is_empty());
        let src = vec![0i16, 1000, -1000, 32767, -32768];
        assert_eq!(resample_linear_16k(&src, 16_000), src);
    }

    #[test]
    fn upsamples_16k_to_48k_3x_preserving_endpoints_and_length() {
        // 128 samples @ 16 kHz (8 ms) -> 384 samples @ 48 kHz
        let src: Vec<i16> = (0..128).map(|i| (i * 100) as i16).collect();
        let out = resample_linear_16k(&src, 48_000);
        assert_eq!(out.len(), 384);
        assert_eq!(out[0], 0);
        assert_eq!(out[3], 100);
        assert_eq!(out[6], 200);
        // Last samples clamp to src[127] = 12700
        assert_eq!(out[381], 12700);
        assert_eq!(out[383], 12700);
    }

    #[test]
    fn upsamples_16k_to_44100_approx_ratio() {
        let src = vec![1000i16; 160]; // 10ms @ 16k
        let out = resample_linear_16k(&src, 44_100);
        assert_eq!(out.len(), 441);
        assert!(out.iter().all(|&s| s == 1000));
    }
}
