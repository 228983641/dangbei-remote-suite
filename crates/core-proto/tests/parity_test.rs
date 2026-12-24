use core_proto::hbg_decoder::{frame60_to_sbc, StreamingHbgDecoder, SAMPLES_PER_FRAME};

fn read_fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
}

fn assert_seq_parity(prefix: &str) {
    let frames_bytes = read_fixture(&format!("{prefix}_frames60.bin"));
    let expected_sbc = read_fixture(&format!("{prefix}_sbc64.bin"));
    let expected_pcm_0db = read_fixture(&format!("{prefix}_pcm_0db.bin"));
    let expected_pcm_14db = read_fixture(&format!("{prefix}_pcm_14db.bin"));

    assert_eq!(frames_bytes.len() % 60, 0);
    let n = frames_bytes.len() / 60;
    assert!(n > 0);
    assert_eq!(expected_sbc.len(), n * 64);
    assert_eq!(expected_pcm_0db.len(), n * SAMPLES_PER_FRAME * 2);
    assert_eq!(expected_pcm_14db.len(), n * SAMPLES_PER_FRAME * 2);

    // 1. Check 60B -> 64B SBC header + decrypted payload byte-for-byte
    for i in 0..n {
        let f60: &[u8; 60] = frames_bytes[i * 60..(i + 1) * 60].try_into().unwrap();
        let actual_sbc = frame60_to_sbc(f60);
        let exp_sbc = &expected_sbc[i * 64..(i + 1) * 64];
        assert_eq!(
            actual_sbc.as_slice(),
            exp_sbc,
            "{prefix} frame {i}: SBC64 mismatch"
        );
    }

    // 2. Check sequential multi-frame decoding at gain_db = 0.0 and gain_db = 14.0
    for (gain_db, expected_pcm, label) in [
        (0.0_f32, &expected_pcm_0db, "0db"),
        (14.0_f32, &expected_pcm_14db, "14db"),
    ] {
        let rms_json: Vec<f64> = serde_json::from_slice(&read_fixture(&format!(
            "{prefix}_rms_{label}.json"
        )))
        .unwrap();
        assert_eq!(rms_json.len(), n);

        let mut dec = StreamingHbgDecoder::new(gain_db);
        for i in 0..n {
            let f60: &[u8; 60] = frames_bytes[i * 60..(i + 1) * 60].try_into().unwrap();
            let (samples, rms) = dec.decode_frame60(f60);
            let mut actual_bytes = Vec::with_capacity(SAMPLES_PER_FRAME * 2);
            for s in samples {
                actual_bytes.extend_from_slice(&s.to_le_bytes());
            }
            let exp_bytes = &expected_pcm[i * 256..(i + 1) * 256];
            assert_eq!(
                actual_bytes.as_slice(),
                exp_bytes,
                "{prefix} ({label}) frame {i}: PCM mismatch (rms={rms})"
            );
            assert!(
                (f64::from(rms) - rms_json[i]).abs() < 1e-5,
                "{prefix} ({label}) frame {i}: RMS mismatch: actual={rms}, expected={}",
                rms_json[i]
            );
        }
    }
}

#[test]
fn parity_real_speech_50_frames() {
    assert_seq_parity("speech");
}

#[test]
fn parity_smoke_and_synthetic_edge_frames() {
    assert_seq_parity("edge");
}

#[test]
fn reset_reproduces_identical_first_frame_output() {
    let frames_bytes = read_fixture("speech_frames60.bin");
    let f0: &[u8; 60] = frames_bytes[0..60].try_into().unwrap();
    let f1: &[u8; 60] = frames_bytes[60..120].try_into().unwrap();

    let mut dec = StreamingHbgDecoder::new(14.0);
    let (pcm0_a, _) = dec.decode_frame60(f0);
    let _ = dec.decode_frame60(f1);
    dec.reset();
    let (pcm0_b, _) = dec.decode_frame60(f0);
    assert_eq!(pcm0_a, pcm0_b);
}
