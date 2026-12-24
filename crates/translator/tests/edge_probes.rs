use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use translator::{
    FreeEndpoint, FreeFallbackProvider, LlmProvider, MagpieProvider, RouterMode, TranslateError,
    TranslateProvider, TranslateRequest, TranslatorRouter,
};

fn closed_localhost_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

fn spawn_single_response_server(status_line: &str, body: &str) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let status = status_line.to_owned();
    let body = body.to_owned();
    let jh = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "{status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (port, jh)
}

#[test]
fn probe_empty_and_whitespace_text_rejected_immediately() {
    let router = TranslatorRouter::default();
    for empty in ["", "   ", "\n\t\r "] {
        let req = TranslateRequest::to_target(empty, "zh-CN");
        assert!(matches!(router.translate(&req), Err(TranslateError::EmptyInput)));
        assert!(matches!(router.free.translate(&req), Err(TranslateError::EmptyInput)));
        assert!(matches!(router.magpie.translate(&req), Err(TranslateError::EmptyInput)));
    }
    let llm = LlmProvider::new("http://127.0.0.1:1/v1", "sk-test", "gpt-4o-mini");
    assert!(matches!(
        llm.translate(&TranslateRequest::to_target("   ", "zh-CN")),
        Err(TranslateError::EmptyInput)
    ));
}

#[test]
fn probe_unreachable_llm_and_closed_magpie_fast_fallback() {
    let closed_magpie = closed_localhost_port();
    let closed_llm = closed_localhost_port();
    let (mock_free_port, free_srv) = spawn_single_response_server(
        "HTTP/1.1 200 OK",
        r#"[[["你好世界","Hello world",null,null,1]],null,"en"]"#,
    );

    let mut router = TranslatorRouter {
        mode: RouterMode::Auto,
        magpie: MagpieProvider::new(format!("http://127.0.0.1:{closed_magpie}"), "auto/gemini-4-argon")
            .with_connect_timeout(Duration::from_millis(150)),
        llm: LlmProvider::new(
            format!("http://127.0.0.1:{closed_llm}/v1"),
            "sk-dummy",
            "gpt-4o-mini",
        )
        .with_timeouts(Duration::from_millis(200), Duration::from_millis(500)),
        free: FreeFallbackProvider::new(FreeEndpoint::GoogleFirst).with_endpoints(
            format!("http://127.0.0.1:{mock_free_port}/translate_a/single"),
            format!("http://127.0.0.1:{closed_llm}/get"),
        ),
        fallback_to_free: true,
        prefer_llm_over_magpie: true,
        magpie_probe_timeout: Duration::from_millis(150),
    };

    let started = Instant::now();
    let resp = router
        .translate(&TranslateRequest::to_target("Hello world", "zh-CN"))
        .expect("should fall back to free provider cleanly");
    let elapsed = started.elapsed();

    assert_eq!(resp.translated_text, "你好世界");
    assert_eq!(resp.provider_used, "free");
    assert!(resp.fallback_used);
    assert!(
        elapsed < Duration::from_secs(3),
        "fallback took too long on closed ports: {elapsed:?}"
    );
    free_srv.join().unwrap();

    // Without fallback_to_free, closed LLM in Llm mode must return an error promptly
    router.mode = RouterMode::Llm;
    router.fallback_to_free = false;
    let err_started = Instant::now();
    let err = router
        .translate(&TranslateRequest::to_target("Hello", "zh-CN"))
        .unwrap_err();
    assert!(!matches!(err, TranslateError::EmptyInput));
    assert!(err_started.elapsed() < Duration::from_secs(3));
}
