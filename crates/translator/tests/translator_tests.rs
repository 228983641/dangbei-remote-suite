use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use core_proto::config::TranslationConfig;
use translator::{
    FreeEndpoint, FreeFallbackProvider, LlmProvider, MagpieProvider, TranslateError,
    TranslateProvider, TranslateRequest, TranslatorRouter,
};

struct MockResponse {
    status: u16,
    body: String,
}

fn spawn_mock_server<F>(handler: F) -> (SocketAddr, Arc<AtomicBool>, thread::JoinHandle<()>)
where
    F: Fn(&str, &str, &str) -> MockResponse + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.set_nonblocking(true).expect("set nonblocking");
    let addr = listener.local_addr().expect("local_addr");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let handler = Arc::new(handler);

    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                    let mut request_line = String::new();
                    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                        continue;
                    }
                    let mut parts = request_line.split_whitespace();
                    let _method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("").to_owned();

                    let mut content_length = 0usize;
                    let mut auth_header = String::new();
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            break;
                        }
                        if let Some((k, v)) = trimmed.split_once(':') {
                            if k.eq_ignore_ascii_case("content-length") {
                                content_length = v.trim().parse().unwrap_or(0);
                            } else if k.eq_ignore_ascii_case("authorization") {
                                auth_header = v.trim().to_owned();
                            }
                        }
                    }

                    let mut body_buf = vec![0u8; content_length];
                    if content_length > 0 {
                        let _ = reader.read_exact(&mut body_buf);
                    }
                    let req_body = String::from_utf8_lossy(&body_buf).to_string();

                    let resp = handler(&path, &auth_header, &req_body);
                    let status_text = match resp.status {
                        200 => "OK",
                        401 => "Unauthorized",
                        500 => "Internal Server Error",
                        _ => "Error",
                    };
                    let raw = format!(
                        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp.status,
                        status_text,
                        resp.body.len(),
                        resp.body
                    );
                    let _ = stream.write_all(raw.as_bytes());
                    let _ = stream.flush();
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    (addr, stop, handle)
}

fn closed_local_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    listener.local_addr().expect("local_addr").port()
}

#[test]
fn llm_provider_normalizes_url_sends_bearer_and_parses_content() {
    let (addr, stop, handle) = spawn_mock_server(|path, auth, body| {
        assert_eq!(path, "/v1/chat/completions");
        assert_eq!(auth, "Bearer sk-test-123");
        assert!(body.contains("gpt-4o-mini"));
        MockResponse {
            status: 200,
            body: r#"{"choices":[{"message":{"content":"  你好，世界  "}}]}"#.to_owned(),
        }
    });

    // Base URL without trailing /v1 should normalize cleanly
    let llm_no_v1 = LlmProvider::new(format!("http://{addr}"), "sk-test-123", "gpt-4o-mini");
    assert_eq!(
        llm_no_v1.completions_url(),
        format!("http://{addr}/v1/chat/completions")
    );
    let res = llm_no_v1
        .translate(&TranslateRequest::new("Hello world", "en", "zh-CN"))
        .expect("llm translate");
    assert_eq!(res.translated_text, "你好，世界");
    assert_eq!(res.provider_used, "llm");
    assert!(!res.fallback_used);

    // Base URL with trailing /v1/ should also normalize cleanly
    let llm_with_v1 = LlmProvider::new(format!("http://{addr}/v1/"), "sk-test-123", "gpt-4o-mini");
    assert_eq!(
        llm_with_v1.completions_url(),
        format!("http://{addr}/v1/chat/completions")
    );
    let res2 = llm_with_v1
        .translate(&TranslateRequest::to_target("Hello", "zh-CN"))
        .expect("llm translate with /v1/");
    assert_eq!(res2.translated_text, "你好，世界");

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
}

#[test]
fn magpie_provider_lists_models_and_translates() {
    let (addr, stop, handle) = spawn_mock_server(|path, _auth, body| match path {
        "/v1/models" => MockResponse {
            status: 200,
            body: r#"{"data":[{"id":"auto/gemini-4-argon"},{"id":"gpt-5"}]}"#.to_owned(),
        },
        "/v1/chat/completions" => {
            assert!(body.contains("auto/gemini-4-argon"));
            MockResponse {
                status: 200,
                body: r#"{"choices":[{"message":{"content":"测试翻译结果"}}]}"#.to_owned(),
            }
        }
        _ => MockResponse {
            status: 404,
            body: "not found".to_owned(),
        },
    });

    let magpie = MagpieProvider::new(format!("http://{addr}"), "auto/gemini-4-argon");
    let models = magpie.list_models().expect("list_models");
    assert_eq!(models, vec!["auto/gemini-4-argon", "gpt-5"]);

    let resp = magpie
        .translate(&TranslateRequest::to_target("Test translation", "zh-CN"))
        .expect("magpie translate");
    assert_eq!(resp.translated_text, "测试翻译结果");
    assert_eq!(resp.provider_used, "magpie");
    assert!(!resp.fallback_used);

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
}

#[test]
fn magpie_closed_port_fails_fast_under_300ms() {
    let port = closed_local_port();
    let magpie = MagpieProvider::new(format!("http://127.0.0.1:{port}"), "auto/gemini-4-argon");
    let started = Instant::now();
    let err = magpie
        .translate(&TranslateRequest::to_target("hello", "zh-CN"))
        .expect_err("closed port must fail");
    let elapsed = started.elapsed();
    assert!(
        matches!(err, TranslateError::Unavailable(_)),
        "expected Unavailable, got {err:?}"
    );
    assert!(
        elapsed < Duration::from_millis(300),
        "Magpie fast-fail took too long: {elapsed:?}"
    );
}

#[test]
fn free_fallback_google_gtx_and_mymemory_mock() {
    let (addr, stop, handle) = spawn_mock_server(|path, _auth, _body| {
        if path.starts_with("/translate_a/single") {
            MockResponse {
                status: 500,
                body: "simulated google outage".to_owned(),
            }
        } else if path.starts_with("/get?") {
            MockResponse {
                status: 200,
                body: r#"{"responseData":{"translatedText":"当贝遥控器"},"responseStatus":200}"#
                    .to_owned(),
            }
        } else {
            MockResponse {
                status: 404,
                body: "unknown".to_owned(),
            }
        }
    });

    let free = FreeFallbackProvider::new(FreeEndpoint::GoogleFirst).with_endpoints(
        format!("http://{addr}/translate_a/single"),
        format!("http://{addr}/get"),
    );

    let resp = free
        .translate(&TranslateRequest::new("Dangbei remote", "en", "zh-CN"))
        .expect("mymemory fallback should succeed when google returns 500");
    assert_eq!(resp.translated_text, "当贝遥控器");
    assert_eq!(resp.provider_used, "free");

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
}

#[test]
fn free_fallback_parses_multi_segment_google_gtx() {
    let (addr, stop, handle) = spawn_mock_server(|path, _auth, _body| {
        assert!(path.starts_with("/translate_a/single?client=gtx"));
        MockResponse {
            status: 200,
            body: r#"[[["第一句。","First sentence.",null,null,10],["第二句。","Second sentence.",null,null,10]],null,"en"]"#.to_owned(),
        }
    });

    let free = FreeFallbackProvider::new(FreeEndpoint::GoogleFirst).with_endpoints(
        format!("http://{addr}/translate_a/single"),
        format!("http://{addr}/get"),
    );
    let resp = free
        .translate(&TranslateRequest::to_target(
            "First sentence. Second sentence.",
            "zh-CN",
        ))
        .expect("google gtx parse");
    assert_eq!(resp.translated_text, "第一句。第二句。");

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
}

#[test]
fn router_modes_and_auto_routing_with_fallback() {
    let (magpie_addr, magpie_stop, magpie_handle) = spawn_mock_server(|path, _, _| match path {
        "/v1/chat/completions" => MockResponse {
            status: 200,
            body: r#"{"choices":[{"message":{"content":"来自Magpie"}}]}"#.to_owned(),
        },
        _ => MockResponse {
            status: 500,
            body: "err".to_owned(),
        },
    });

    let (llm_addr, llm_stop, llm_handle) = spawn_mock_server(|path, auth, _| {
        assert_eq!(path, "/v1/chat/completions");
        assert_eq!(auth, "Bearer test-key");
        MockResponse {
            status: 200,
            body: r#"{"choices":[{"message":{"content":"来自LLM"}}]}"#.to_owned(),
        }
    });

    let (free_addr, free_stop, free_handle) = spawn_mock_server(|path, _, _| {
        if path.starts_with("/translate_a/single") {
            MockResponse {
                status: 200,
                body: r#"[[["来自Free","from free",null,null,10]],null,"en"]"#.to_owned(),
            }
        } else {
            MockResponse {
                status: 404,
                body: "nope".to_owned(),
            }
        }
    });

    // 1. "auto" mode with live Magpie routes to Magpie
    let mut cfg = TranslationConfig::default();
    cfg.provider = "auto".to_owned();
    cfg.magpie_base_url = format!("http://{magpie_addr}");
    cfg.llm_base_url = format!("http://{llm_addr}/v1");
    cfg.llm_api_key = "test-key".to_owned();
    let mut router = TranslatorRouter::from_config(&cfg);
    router.free = FreeFallbackProvider::new(FreeEndpoint::GoogleFirst).with_endpoints(
        format!("http://{free_addr}/translate_a/single"),
        format!("http://{free_addr}/get"),
    );

    let r1 = router
        .translate(&TranslateRequest::to_target("hello", "zh-CN"))
        .expect("auto -> magpie");
    assert_eq!(r1.provider_used, "magpie");
    assert_eq!(r1.translated_text, "来自Magpie");
    assert!(!r1.fallback_used);

    // 2. "auto" with prefer_llm = true routes to LLM
    let r2 = router
        .clone()
        .with_prefer_llm(true)
        .translate(&TranslateRequest::to_target("hello", "zh-CN"))
        .expect("auto prefer llm");
    assert_eq!(r2.provider_used, "llm");
    assert_eq!(r2.translated_text, "来自LLM");
    assert!(!r2.fallback_used);

    // 3. "auto" when Magpie port is closed (< 300ms) and llm_api_key is empty routes to free
    let closed_port = closed_local_port();
    let mut cfg_no_key = cfg.clone();
    cfg_no_key.magpie_base_url = format!("http://127.0.0.1:{closed_port}");
    cfg_no_key.llm_api_key.clear();
    let mut router_no_key = TranslatorRouter::from_config(&cfg_no_key);
    router_no_key.free = router.free.clone();
    let started = Instant::now();
    let r3 = router_no_key
        .translate(&TranslateRequest::to_target("hello", "zh-CN"))
        .expect("auto closed magpie -> free");
    assert!(
        started.elapsed() < Duration::from_millis(350),
        "closed magpie stall detected: {:?}",
        started.elapsed()
    );
    assert_eq!(r3.provider_used, "free");
    assert_eq!(r3.translated_text, "来自Free");

    // 4. Explicit "magpie" failing with fallback_to_free = true falls back with fallback_used = true
    let mut cfg_magpie_fb = cfg.clone();
    cfg_magpie_fb.provider = "magpie".to_owned();
    cfg_magpie_fb.magpie_base_url = format!("http://127.0.0.1:{closed_port}");
    cfg_magpie_fb.fallback_to_free = true;
    let mut router_magpie_fb = TranslatorRouter::from_config(&cfg_magpie_fb);
    router_magpie_fb.free = router.free.clone();
    let r4 = router_magpie_fb
        .translate(&TranslateRequest::to_target("hello", "zh-CN"))
        .expect("magpie -> free fallback");
    assert_eq!(r4.provider_used, "free");
    assert!(r4.fallback_used);
    assert_eq!(r4.translated_text, "来自Free");

    // 5. Explicit "free" mode
    let mut cfg_free = cfg.clone();
    cfg_free.provider = "free".to_owned();
    let mut router_free = TranslatorRouter::from_config(&cfg_free);
    router_free.free = router.free.clone();
    let r5 = router_free
        .translate(&TranslateRequest::to_target("hello", "zh-CN"))
        .expect("free mode");
    assert_eq!(r5.provider_used, "free");
    assert!(!r5.fallback_used);

    // 6. Explicit "llm" mode
    let mut cfg_llm = cfg.clone();
    cfg_llm.provider = "llm".to_owned();
    let router_llm = TranslatorRouter::from_config(&cfg_llm);
    let r6 = router_llm
        .translate(&TranslateRequest::to_target("hello", "zh-CN"))
        .expect("llm mode");
    assert_eq!(r6.provider_used, "llm");
    assert!(!r6.fallback_used);

    // 7. "auto" with closed Magpie (< 300ms) + non-empty llm_api_key routes cleanly to LLM
    let mut cfg_auto_llm = cfg.clone();
    cfg_auto_llm.provider = "auto".to_owned();
    cfg_auto_llm.magpie_base_url = format!("http://127.0.0.1:{closed_port}");
    let router_auto_llm = TranslatorRouter::from_config(&cfg_auto_llm);
    let started_auto_llm = Instant::now();
    let r7 = router_auto_llm
        .translate(&TranslateRequest::to_target("hello", "zh-CN"))
        .expect("auto closed magpie + api key -> llm");
    assert!(
        started_auto_llm.elapsed() < Duration::from_millis(350),
        "closed magpie stall detected: {:?}",
        started_auto_llm.elapsed()
    );
    assert_eq!(r7.provider_used, "llm");
    assert_eq!(r7.translated_text, "来自LLM");
    assert!(!r7.fallback_used);

    // 8. Explicit "llm" failing with fallback_to_free = true falls back to free with fallback_used = true
    let mut cfg_llm_fb = cfg;
    cfg_llm_fb.provider = "llm".to_owned();
    cfg_llm_fb.llm_base_url = format!("http://127.0.0.1:{closed_port}/v1");
    cfg_llm_fb.fallback_to_free = true;
    let mut router_llm_fb = TranslatorRouter::from_config(&cfg_llm_fb);
    router_llm_fb.free = router.free.clone();
    let r8 = router_llm_fb
        .translate(&TranslateRequest::to_target("hello", "zh-CN"))
        .expect("llm -> free fallback");
    assert_eq!(r8.provider_used, "free");
    assert!(r8.fallback_used);
    assert_eq!(r8.translated_text, "来自Free");

    magpie_stop.store(true, Ordering::Relaxed);
    llm_stop.store(true, Ordering::Relaxed);
    free_stop.store(true, Ordering::Relaxed);
    let _ = magpie_handle.join();
    let _ = llm_handle.join();
    let _ = free_handle.join();
}

#[test]
fn live_magpie_models_smoke_test() {
    let magpie = MagpieProvider::default();
    if !magpie.is_reachable() {
        eprintln!("SKIP live_magpie_models_smoke_test: 127.0.0.1:3425 is not listening");
        return;
    }
    let models = magpie
        .list_models()
        .expect("127.0.0.1:3425 is reachable so /v1/models must succeed");
    assert!(
        !models.is_empty(),
        "Magpie /v1/models returned empty model list"
    );
}

#[test]
fn live_free_fallback_smoke_test() {
    let free = FreeFallbackProvider::default()
        .with_timeouts(Duration::from_secs(3), Duration::from_secs(5));
    match free.translate(&TranslateRequest::new("Hello world", "en", "zh-CN")) {
        Ok(resp) => {
            assert!(!resp.translated_text.is_empty());
            assert_eq!(resp.provider_used, "free");
        }
        Err(err) => {
            eprintln!("SKIP live_free_fallback_smoke_test (offline/blocked): {err}");
        }
    }
}
