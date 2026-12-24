use core_proto::config::AppConfig;
use core_proto::hbg_decoder::{SAMPLES_PER_FRAME, StreamingHbgDecoder, frame60_to_sbc};
use core_proto::ime_profiles::{HotkeyMode, HotkeyOutput, HotkeyStateMachine, IME_PRESETS, parse_hotkey};
use core_proto::ipc::{Command, CommandAck, HeartbeatStats, PipeFrame, PipeMessage};
use core_proto::key_mapper::{KeyMapperEngine, MapperOutput};
use core_proto::sbc::sbc_crc8;

#[test]
fn probe_hbg_decoder_corrupt_and_partial_frames() {
    let mut dec = StreamingHbgDecoder::new(14.0);
    // Seed state with a non-zero frame first
    let seed = [0x5Au8; 60];
    let (seed_pcm, _) = dec.decode_frame60(&seed);
    assert!(seed_pcm.iter().any(|&s| s != 0));

    // Empty and truncated SBC slices (0..63 bytes)
    for len in [0usize, 1, 2, 3, 4, 15, 63] {
        let mut partial = vec![0u8; len];
        if len >= 1 {
            partial[0] = 0x9C;
        }
        if len >= 2 {
            partial[1] = 0x31;
        }
        if len >= 3 {
            partial[2] = 0x1C;
        }
        let (pcm, rms) = dec.decode_sbc(&partial);
        assert_eq!(pcm, [0i16; SAMPLES_PER_FRAME], "len={len}");
        assert_eq!(rms, 0.0, "len={len}");
        assert!(rms.is_finite());
    }

    // Corrupt sync bytes (0x00, 0xFF, mSBC 0xAD with bad header)
    for bad_sync in [0x00u8, 0xFF, 0xAD, 0x9B] {
        let mut pkt = frame60_to_sbc(&seed);
        pkt[0] = bad_sync;
        let (pcm, rms) = dec.decode_sbc(&pkt);
        assert_eq!(pcm, [0i16; SAMPLES_PER_FRAME], "bad_sync=0x{bad_sync:02x}");
        assert_eq!(rms, 0.0);
    }

    // Bad CRC8
    let mut bad_crc = frame60_to_sbc(&seed);
    bad_crc[3] ^= 0x01;
    let (pcm, rms) = dec.decode_sbc(&bad_crc);
    assert_eq!(pcm, [0i16; SAMPLES_PER_FRAME]);
    assert_eq!(rms, 0.0);

    // Out-of-bounds bitpool (> 128 for mono 8 subbands)
    let mut bad_bp = frame60_to_sbc(&seed);
    bad_bp[2] = 129;
    bad_bp[3] = sbc_crc8(&[bad_bp[1], bad_bp[2], bad_bp[4], bad_bp[5], bad_bp[6], bad_bp[7]]);
    let (pcm, rms) = dec.decode_sbc(&bad_bp);
    assert_eq!(pcm, [0i16; SAMPLES_PER_FRAME]);
    assert_eq!(rms, 0.0);

    // Confirm reset happened cleanly: decoding `seed` matches fresh decoder
    let mut fresh = StreamingHbgDecoder::new(14.0);
    let (expected_pcm, expected_rms) = fresh.decode_frame60(&seed);
    let (actual_pcm, actual_rms) = dec.decode_frame60(&seed);
    assert_eq!(actual_pcm, expected_pcm);
    assert_eq!(actual_rms, expected_rms);
}

#[test]
fn probe_hbg_decoder_zero_max_alternating_and_rapid_gain_changes() {
    let mut dec = StreamingHbgDecoder::new(0.0);

    // Zeroed 60B frame
    let zeros = [0u8; 60];
    let (pcm_z, rms_z) = dec.decode_frame60(&zeros);
    assert!(rms_z.is_finite());
    assert!(pcm_z.iter().all(|&s| (-32768..=32767).contains(&s)));

    // Max-amplitude / alternating frames
    let all_ff = [0xFFu8; 60];
    let alt_aa = [0xAAu8; 60];
    let alt_55 = [0x55u8; 60];
    let mut checkerboard = [0u8; 60];
    for (i, b) in checkerboard.iter_mut().enumerate() {
        *b = if i % 2 == 0 { 0xFF } else { 0x00 };
    }

    // Rapid gain changes: 0 dB -> +24 dB -> 0 dB -> -24 dB -> 0 dB
    for (idx, frame) in [zeros, all_ff, alt_aa, alt_55, checkerboard]
        .iter()
        .cycle()
        .take(30)
        .enumerate()
    {
        let gain = match idx % 4 {
            0 => 0.0,
            1 => 24.0,
            2 => 0.0,
            _ => -24.0,
        };
        dec.set_gain_db(gain);
        let (pcm, rms) = dec.decode_frame60(frame);
        assert!(rms.is_finite(), "non-finite RMS at iter {idx} gain {gain}");
        assert!(rms >= 0.0 && rms <= 1.0001, "RMS out of range: {rms}");
        let _ = pcm;
    }

    // Explicit reset() restores identical synthesis ring buffer V state at 0 dB
    dec.set_gain_db(0.0);
    dec.reset();
    let (pcm_after, rms_after) = dec.decode_frame60(&alt_aa);

    let mut fresh = StreamingHbgDecoder::new(0.0);
    let (pcm_fresh, rms_fresh) = fresh.decode_frame60(&alt_aa);
    assert_eq!(pcm_after, pcm_fresh);
    assert_eq!(rms_after, rms_fresh);
}

#[test]
fn probe_hbg_decoder_stereo_valid_crc_packet() {
    // Valid-CRC Stereo (mode=2 -> 0x08), 16 blocks (0x30), 8 subbands (0x01), 16kHz (0x00)
    // byte1 = 0x39, bitpool = 28 (0x1C)
    // 16 blocks * 8 subbands * 2 channels = 256 samples > SAMPLES_PER_FRAME (128).
    let mut pkt = [0u8; 96];
    pkt[0] = 0x9C;
    pkt[1] = 0x39;
    pkt[2] = 0x1C;
    // CRC over header bytes 1..2 + scale factors (8 bytes = 16 * 4 bits for 2 channels * 8 subbands)
    let mut crc_in = Vec::with_capacity(10);
    crc_in.push(pkt[1]);
    crc_in.push(pkt[2]);
    crc_in.extend_from_slice(&pkt[4..12]);
    pkt[3] = sbc_crc8(&crc_in);

    let mut dec = StreamingHbgDecoder::new(0.0);
    let (pcm, rms) = dec.decode_sbc(&pkt);
    assert_eq!(pcm, [0i16; SAMPLES_PER_FRAME]);
    assert_eq!(rms, 0.0);
}

#[test]
fn probe_key_mapper_raw_notify_and_suite_bindings() {
    let mut engine = KeyMapperEngine::default();

    // Learn unknown vendor RawNotify on side_red
    engine.start_learn_button(Some("side_red".to_owned()));
    let learned = engine.on_raw_notify(0x0044, &[0xDE, 0xAD, 0xBE, 0xEF, 0x99], 100);
    assert!(learned.iter().any(|o| matches!(
        o,
        MapperOutput::LearnedButton { button_id, code, .. }
        if button_id == "side_red" && code == "h0044:deadbeef"
    )));
    assert_eq!(engine.button_codes.get("side_red").map(String::as_str), Some("h0044:deadbeef"));

    // Bind side_red single/double/long and other keys to the 4 suite actions
    engine.button_actions.insert("side_red".to_owned(), "screenshot_region".to_owned());
    engine.button_double_actions.insert("side_red".to_owned(), "screenshot_ocr".to_owned());
    engine.button_actions.insert("menu".to_owned(), "screenshot_translate".to_owned());
    engine.button_actions.insert("home".to_owned(), "pin_capture".to_owned());

    // Single raw notify -> schedules single click (double action is set), fires after 260ms
    let r1 = engine.on_raw_notify(0x0044, &[0xDE, 0xAD, 0xBE, 0xEF, 0x99], 1000);
    assert!(!r1.iter().any(|o| matches!(o, MapperOutput::ExecuteAction(_))));
    assert_eq!(
        engine.tick(1270),
        vec![MapperOutput::ExecuteAction("screenshot_region".to_owned())]
    );

    // Double raw notify within 260ms -> fires screenshot_ocr immediately
    engine.on_raw_notify(0x0044, &[0xDE, 0xAD, 0xBE, 0xEF], 2000);
    let r2 = engine.on_raw_notify(0x0044, &[0xDE, 0xAD, 0xBE, 0xEF], 2100);
    assert!(r2.iter().any(|o| matches!(o, MapperOutput::ExecuteAction(a) if a == "screenshot_ocr")));

    // Consumer keys bound to screenshot_translate & pin_capture
    let tr = engine.on_consumer_report(&[0x40, 0x00, 0, 0, 0, 0], 3000);
    assert!(tr.iter().any(|o| matches!(o, MapperOutput::ExecuteAction(a) if a == "screenshot_translate")));
    let pin = engine.on_consumer_report(&[0x23, 0x02, 0, 0, 0, 0], 3100);
    assert!(pin.iter().any(|o| matches!(o, MapperOutput::ExecuteAction(a) if a == "pin_capture")));

    // AppConfig roundtrip with suite action bindings
    let mut cfg = AppConfig::default();
    cfg.button_actions.insert("side_red".to_owned(), "screenshot_ocr".to_owned());
    let json = serde_json::to_string(&cfg).unwrap();
    let parsed: AppConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed.button_actions.get("side_red").map(String::as_str), Some("screenshot_ocr"));
}

#[test]
fn probe_key_mapper_double_click_vs_long_press_race() {
    let mut engine = KeyMapperEngine::default();
    // side_red (kbd:0x40) has single=undo, double=qq_screenshot, long=clear_input.
    // Press 1 at t=100, release 1 at t=150 -> pending_clicks deadline = 410ms.
    engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 100);
    engine.on_key_report(&[0, 0, 0x00, 0, 0, 0, 0, 0], 150);

    // Press 2 starts at t=390 (gap=240ms < 260ms double-click window!) and is held until t=430 (40ms tap).
    engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 390);
    // Tick runs at t=415 while 2nd press is still held down!
    let mid_tick = engine.tick(415);
    let rel2 = engine.on_key_report(&[0, 0, 0x00, 0, 0, 0, 0, 0], 430);
    let late_tick = engine.tick(700);

    let mut actions = Vec::new();
    for o in mid_tick.into_iter().chain(rel2).chain(late_tick) {
        if let MapperOutput::ExecuteAction(a) = o {
            actions.push(a);
        }
    }
    assert_eq!(
        actions,
        vec!["qq_screenshot".to_owned()],
        "legitimate double-click with 240ms gap and 40ms 2nd press produced wrong actions: {actions:?}"
    );
}

#[test]
fn probe_all_7_ime_presets_and_ipc_edge_cases() {
    assert_eq!(IME_PRESETS.len(), 7);
    for p in IME_PRESETS {
        let mut sm = HotkeyStateMachine::new(p.hotkey, p.mode);
        let start = sm.on_voice_start();
        let stop = sm.on_voice_stop();
        match p.mode {
            HotkeyMode::Hold => {
                assert!(matches!(start, Some(HotkeyOutput::PressSequence(_))), "{}", p.id);
                assert!(matches!(stop, Some(HotkeyOutput::ReleaseSequence(_))), "{}", p.id);
                assert!(!parse_hotkey(p.hotkey).is_empty());
            }
            HotkeyMode::Toggle => {
                assert!(matches!(start, Some(HotkeyOutput::Tap(_))), "{}", p.id);
                assert!(matches!(stop, Some(HotkeyOutput::Tap(_))), "{}", p.id);
                assert!(!parse_hotkey(p.hotkey).is_empty());
            }
            HotkeyMode::None => {
                assert_eq!(start, None);
                assert_eq!(stop, None);
            }
        }
    }

    // IPC invalid RawNotify length (>20 bytes or 0 bytes)
    assert!(PipeMessage::RawNotify { handle: 1, payload: vec![] }.encode_payload().is_err());
    assert!(PipeMessage::RawNotify { handle: 1, payload: vec![1; 21] }.encode_payload().is_err());

    // HeartbeatStats & CommandAck roundtrip
    let ack = PipeFrame::new(
        0,
        PipeMessage::CommandAck(CommandAck {
            cmd: Command::GetStats,
            ok: false,
            win32_err: 5,
            message: "access denied".to_owned(),
        }),
    );
    let raw = ack.encode().unwrap();
    let (decoded, used) = PipeFrame::decode(&raw).unwrap();
    assert_eq!(used, raw.len());
    assert_eq!(decoded, ack);

    let hs = PipeMessage::HeartbeatStats(HeartbeatStats::default());
    let f = PipeFrame::new(1, hs.clone()).encode().unwrap();
    assert_eq!(PipeFrame::decode(&f).unwrap().0.msg, hs);
}
