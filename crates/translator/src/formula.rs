use std::time::{Duration, Instant};

use crate::llm::parse_chat_completion_content;
use crate::{TranslateError, TranslateResponse, build_http_agent, map_ureq_error};

const BASE64_TABLE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Pure-Rust RFC 4648 Base64 encoder (zero extra dependency).
pub fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(BASE64_TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(BASE64_TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(BASE64_TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(BASE64_TABLE[(n & 0x3F) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(BASE64_TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(BASE64_TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(BASE64_TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(BASE64_TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(BASE64_TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push('=');
    }
    out
}

/// Strip markdown code fences or redundant outer `$$` wrappers from LLM LaTeX output.
pub fn normalize_latex_output(raw: &str) -> String {
    let mut s = raw.trim().to_owned();
    if s.starts_with("```") {
        if let Some(nl) = s.find('\n') {
            s = s[nl + 1..].to_owned();
        }
        if let Some(end) = s.rfind("```") {
            s = s[..end].to_owned();
        }
        s = s.trim().to_owned();
    }
    if s.starts_with("$$") && s.ends_with("$$") && s.len() >= 4 {
        s = s[2..s.len() - 2].trim().to_owned();
    } else if s.starts_with(r"\[") && s.ends_with(r"\]") && s.len() >= 4 {
        s = s[2..s.len() - 2].trim().to_owned();
    }
    s
}

/// Call an OpenAI-compatible chat completions endpoint (Magpie or LLM) to convert a math
/// formula image (multimodal `image_url` PNG) and/or OCR text into clean LaTeX.
pub fn post_formula_latex(
    url: &str,
    api_key: Option<&str>,
    model: &str,
    png_bytes: Option<&[u8]>,
    ocr_text: &str,
    connect_timeout: Duration,
    request_timeout: Duration,
) -> Result<TranslateResponse, TranslateError> {
    if png_bytes.is_none() && ocr_text.trim().is_empty() {
        return Err(TranslateError::EmptyInput);
    }

    let started = Instant::now();
    let system_prompt = "You are a precise mathematical OCR and LaTeX transcription engine. \
        Convert the provided mathematical formula image or text into clean, valid LaTeX. \
        Output ONLY the raw LaTeX expression without markdown code fences, explanations, or surrounding prose.";

    let user_content = if let Some(png) = png_bytes {
        let b64 = encode_base64(png);
        let data_url = format!("data:image/png;base64,{b64}");
        let mut text_part = "Transcribe the mathematical formula in this image into pure LaTeX."
            .to_owned();
        if !ocr_text.trim().is_empty() {
            text_part.push_str("\nOCR hint: ");
            text_part.push_str(ocr_text.trim());
        }
        serde_json::json!([
            { "type": "text", "text": text_part },
            { "type": "image_url", "image_url": { "url": data_url } }
        ])
    } else {
        serde_json::Value::String(format!(
            "Convert this OCR mathematical text into clean LaTeX:\n{}",
            ocr_text.trim()
        ))
    };

    let payload = serde_json::json!({
        "model": model,
        "temperature": 0.1,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_content }
        ]
    });

    let json_body = serde_json::to_string(&payload)
        .map_err(|e| TranslateError::Config(format!("failed to serialize formula request: {e}")))?;

    let agent = build_http_agent(connect_timeout, request_timeout);
    let mut builder = agent
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json");

    if let Some(key) = api_key {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            builder = builder.header("Authorization", &format!("Bearer {trimmed}"));
        }
    }

    let mut resp = builder.send(&json_body).map_err(map_ureq_error)?;
    let status = resp.status().as_u16();
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| TranslateError::Network(format!("failed to read formula response: {e}")))?;

    if !(200..300).contains(&status) {
        return Err(TranslateError::HttpStatus { status, body });
    }

    let raw = parse_chat_completion_content(&body)?;
    let latex = normalize_latex_output(&raw);
    Ok(TranslateResponse {
        translated_text: latex,
        provider_used: "formula_latex".to_owned(),
        fallback_used: false,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn base64_and_latex_normalization_work() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");

        assert_eq!(
            normalize_latex_output("```latex\n$$\\frac{a}{b} = c$$\n```"),
            "\\frac{a}{b} = c"
        );
        assert_eq!(
            normalize_latex_output("\\[ E = mc^2 \\]"),
            "E = mc^2"
        );
    }

    #[test]
    fn multimodal_formula_request_sends_image_url_and_normalizes_latex() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut raw = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = stream.read(&mut tmp).unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&tmp[..n]);
                if let Some(hdr_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let hdrs = String::from_utf8_lossy(&raw[..hdr_end]);
                    let content_len = hdrs
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    if raw.len() >= hdr_end + 4 + content_len {
                        break;
                    }
                }
            }
            let req_text = String::from_utf8_lossy(&raw).into_owned();
            assert!(req_text.contains("data:image/png;base64,"));
            assert!(req_text.contains("x^2 + y^2"));

            let body = r#"{"choices":[{"message":{"content":"```latex\n\\int_0^1 x^2\\,dx = \\frac{1}{3}\n```"}}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
        });

        let url = format!("http://{addr}/v1/chat/completions");
        let res = post_formula_latex(
            &url,
            Some("test-key"),
            "gpt-4o-mini",
            Some(b"\x89PNG\r\n\x1a\nfake"),
            "x^2 + y^2",
            Duration::from_secs(2),
            Duration::from_secs(5),
        )
        .expect("formula request");
        assert_eq!(res.translated_text, r"\int_0^1 x^2\,dx = \frac{1}{3}");
        srv.join().unwrap();
    }
}
