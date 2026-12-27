use std::time::{Duration, Instant};

use flowkey_core::config::{CloudConfig, CloudSttProvider};
use flowkey_core::privacy::AppCategory;

use crate::error::EngineError;
use crate::multipart::MultipartBuilder;

/// Transcription output returned by either the local Whisper sidecar or a cloud STT provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SttResult {
    pub text: String,
    pub latency_ms: u64,
    pub backend: String,
}

/// Transcribes WAV audio bytes using the configured cloud STT provider's default endpoint.
pub fn transcribe_cloud(
    provider: CloudSttProvider,
    cfg: &CloudConfig,
    api_key: &str,
    wav_bytes: &[u8],
    language: &str,
    prompt: &str,
) -> Result<SttResult, EngineError> {
    transcribe_cloud_with_endpoints(provider, cfg, api_key, wav_bytes, language, prompt, None)
}

/// Transcribes WAV audio bytes using the specified cloud STT provider, optionally overriding
/// the base URL (used for local integration tests).
pub fn transcribe_cloud_with_endpoints(
    provider: CloudSttProvider,
    cfg: &CloudConfig,
    api_key: &str,
    wav_bytes: &[u8],
    language: &str,
    prompt: &str,
    base_url_override: Option<&str>,
) -> Result<SttResult, EngineError> {
    if api_key.trim().is_empty() {
        return Err(EngineError::MissingApiKey(format!(
            "missing API key for {}",
            provider.label()
        )));
    }

    let timeout = Duration::from_millis(cfg.timeout_ms.max(1_000));
    let agent = ureq::AgentBuilder::new().timeout(timeout).build();
    let start = Instant::now();

    match provider {
        CloudSttProvider::Groq => {
            let base = base_url_override
                .unwrap_or("https://api.groq.com/openai/v1")
                .trim_end_matches('/');
            let url = format!("{base}/audio/transcriptions");
            transcribe_openai_compat(
                &agent,
                &url,
                api_key,
                &cfg.groq_model,
                wav_bytes,
                language,
                prompt,
                "Groq",
                start,
            )
        }
        CloudSttProvider::OpenAi => {
            let base = base_url_override
                .unwrap_or("https://api.openai.com/v1")
                .trim_end_matches('/');
            let url = format!("{base}/audio/transcriptions");
            transcribe_openai_compat(
                &agent,
                &url,
                api_key,
                &cfg.openai_model,
                wav_bytes,
                language,
                prompt,
                "OpenAI",
                start,
            )
        }
        CloudSttProvider::CustomOpenAiCompat => {
            let raw_base = base_url_override.unwrap_or(cfg.custom_base_url.as_str());
            let base = raw_base.trim().trim_end_matches('/');
            if base.is_empty() {
                return Err(EngineError::InvalidResponse(
                    "custom_base_url must be configured for CustomOpenAiCompat".into(),
                ));
            }
            let url = format!("{base}/audio/transcriptions");
            transcribe_openai_compat(
                &agent,
                &url,
                api_key,
                &cfg.custom_model,
                wav_bytes,
                language,
                prompt,
                "Custom",
                start,
            )
        }
        CloudSttProvider::Deepgram => {
            let base = base_url_override
                .unwrap_or("https://api.deepgram.com")
                .trim_end_matches('/');
            let model = url_encode(&cfg.deepgram_model);
            let mut url = format!("{base}/v1/listen?model={model}&smart_format=true&punctuate=true");
            if !language.trim().is_empty() {
                url.push_str("&language=");
                url.push_str(&url_encode(language.trim()));
            }

            let resp = agent
                .post(&url)
                .set("Authorization", &format!("Token {api_key}"))
                .set("Content-Type", "audio/wav")
                .send_bytes(wav_bytes)
                .map_err(map_ureq_error)?;

            let json: serde_json::Value = resp.into_json().map_err(|e| {
                EngineError::InvalidResponse(format!("invalid Deepgram JSON response: {e}"))
            })?;

            let transcript = json
                .pointer("/results/channels/0/alternatives/0/transcript")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    EngineError::InvalidResponse(
                        "Deepgram response missing results.channels[0].alternatives[0].transcript"
                            .into(),
                    )
                })?
                .trim()
                .to_string();

            Ok(SttResult {
                text: transcript,
                latency_ms: start.elapsed().as_millis() as u64,
                backend: "Deepgram".to_string(),
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn transcribe_openai_compat(
    agent: &ureq::Agent,
    url: &str,
    api_key: &str,
    model: &str,
    wav_bytes: &[u8],
    language: &str,
    prompt: &str,
    backend_label: &str,
    start: Instant,
) -> Result<SttResult, EngineError> {
    let mut mp = MultipartBuilder::new();
    mp.add_file("file", "audio.wav", "audio/wav", wav_bytes);
    mp.add_text("model", model);
    if !language.trim().is_empty() {
        mp.add_text("language", language.trim());
    }
    if !prompt.trim().is_empty() {
        mp.add_text("prompt", prompt);
    }
    mp.add_text("response_format", "json");
    mp.add_text("temperature", "0");

    let (content_type, body) = mp.finish();
    let resp = agent
        .post(url)
        .set("Authorization", &format!("Bearer {api_key}"))
        .set("Content-Type", &content_type)
        .send_bytes(&body)
        .map_err(map_ureq_error)?;

    let json: serde_json::Value = resp.into_json().map_err(|e| {
        EngineError::InvalidResponse(format!("invalid {backend_label} JSON response: {e}"))
    })?;

    let text = json
        .get("text")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            EngineError::InvalidResponse(format!(
                "{backend_label} response missing 'text' field"
            ))
        })?
        .trim()
        .to_string();

    Ok(SttResult {
        text,
        latency_ms: start.elapsed().as_millis() as u64,
        backend: backend_label.to_string(),
    })
}

/// Rewrites or polishes selected text via an OpenAI-compatible chat completions endpoint.
pub fn polish_with_cloud_llm(
    cfg: &CloudConfig,
    api_key: &str,
    text: &str,
    instruction: &str,
    app_category: AppCategory,
) -> Result<String, EngineError> {
    if api_key.trim().is_empty() {
        return Err(EngineError::MissingApiKey(
            "missing API key for cloud LLM polish".into(),
        ));
    }
    let endpoint = cfg.llm_endpoint.trim();
    if endpoint.is_empty() {
        return Err(EngineError::InvalidResponse(
            "llm_endpoint must not be empty".into(),
        ));
    }

    let timeout = Duration::from_millis(cfg.timeout_ms.max(1_000));
    let agent = ureq::AgentBuilder::new().timeout(timeout).build();

    let system_prompt = format!(
        "You are a precise writing editor inside a desktop dictation utility. \
         Target application category: {app_category:?}. \
         Follow the user's editing instruction while preserving the original meaning and facts. \
         NEVER invent facts, names, dates, or claims not present in the input text. \
         Return ONLY the edited text with no preamble, no explanations, and no surrounding quotes."
    );

    let user_prompt = format!("Instruction: {instruction}\n\nText:\n{text}");

    let payload = serde_json::json!({
        "model": cfg.llm_model,
        "temperature": 0.1,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ]
    });

    let resp = agent
        .post(endpoint)
        .set("Authorization", &format!("Bearer {api_key}"))
        .send_json(payload)
        .map_err(map_ureq_error)?;

    let json: serde_json::Value = resp
        .into_json()
        .map_err(|e| EngineError::InvalidResponse(format!("invalid LLM JSON response: {e}")))?;

    let content = json
        .pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            EngineError::InvalidResponse(
                "LLM response missing choices[0].message.content".into(),
            )
        })?
        .trim()
        .to_string();

    Ok(content)
}

fn map_ureq_error(err: ureq::Error) -> EngineError {
    match err {
        ureq::Error::Status(code, resp) => {
            let body = resp.into_string().unwrap_or_default();
            EngineError::Http(format!("HTTP {code}: {body}"))
        }
        ureq::Error::Transport(t) => EngineError::Http(format!("transport error: {t}")),
    }
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    fn spawn_single_http_server(
        response_status: &str,
        response_body: &str,
    ) -> (
        String,
        thread::JoinHandle<(String, Vec<u8>)>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let status = response_status.to_string();
        let body = response_body.to_string();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let raw = read_http_request(&mut stream);
            let split_pos = raw
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .unwrap_or(raw.len());
            let head = String::from_utf8_lossy(&raw[..split_pos]).into_owned();
            let req_body = if split_pos + 4 <= raw.len() {
                raw[split_pos + 4..].to_vec()
            } else {
                Vec::new()
            };

            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
            (head, req_body)
        });

        (format!("http://{addr}"), handle)
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let mut expected_total: Option<usize> = None;

        loop {
            let n = stream.read(&mut tmp).unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);

            if expected_total.is_none() {
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&buf[..pos]);
                    let content_len = headers
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("Content-Length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    expected_total = Some(pos + 4 + content_len);
                }
            }

            if let Some(total) = expected_total {
                if buf.len() >= total {
                    break;
                }
            }
        }
        buf
    }

    #[test]
    fn transcribe_cloud_rejects_empty_api_key() {
        let cfg = CloudConfig::default();
        let err = transcribe_cloud(CloudSttProvider::Groq, &cfg, "   ", b"WAV", "en", "").unwrap_err();
        assert!(matches!(err, EngineError::MissingApiKey(_)));
    }

    #[test]
    fn transcribe_groq_sends_bearer_multipart_and_parses_text() {
        let (base_url, handle) =
            spawn_single_http_server("200 OK", r#"{"text":"hello from groq"}"#);
        let cfg = CloudConfig::default();
        let res = transcribe_cloud_with_endpoints(
            CloudSttProvider::Groq,
            &cfg,
            "gsk_test_123",
            b"RIFF_AUDIO",
            "en",
            "FlowKey",
            Some(&base_url),
        )
        .expect("groq mock request should succeed");

        let (head, body) = handle.join().unwrap();
        let head_lower = head.to_ascii_lowercase();
        assert!(head.starts_with("POST /audio/transcriptions "));
        assert!(head_lower.contains("authorization: bearer gsk_test_123"));
        assert!(head_lower.contains("content-type: multipart/form-data; boundary="));
        let body_str = String::from_utf8_lossy(&body);
        assert!(body_str.contains("whisper-large-v3-turbo"));
        assert!(body_str.contains("RIFF_AUDIO"));
        assert_eq!(res.text, "hello from groq");
        assert_eq!(res.backend, "Groq");
    }

    #[test]
    fn transcribe_openai_and_custom_compat_work_against_mock_http() {
        let (openai_url, h1) =
            spawn_single_http_server("200 OK", r#"{"text":"hello openai"}"#);
        let mut cfg = CloudConfig::default();
        let res1 = transcribe_cloud_with_endpoints(
            CloudSttProvider::OpenAi,
            &cfg,
            "sk-openai-test",
            b"WAV1",
            "en",
            "",
            Some(&openai_url),
        )
        .unwrap();
        let (head1, body1) = h1.join().unwrap();
        assert!(head1.starts_with("POST /audio/transcriptions "));
        assert!(String::from_utf8_lossy(&body1).contains("gpt-4o-mini-transcribe"));
        assert_eq!(res1.text, "hello openai");
        assert_eq!(res1.backend, "OpenAI");

        let (custom_url, h2) =
            spawn_single_http_server("200 OK", r#"{"text":"hello custom"}"#);
        cfg.custom_base_url = custom_url;
        cfg.custom_model = "my-whisper-v1".to_string();
        let res2 = transcribe_cloud_with_endpoints(
            CloudSttProvider::CustomOpenAiCompat,
            &cfg,
            "custom-key",
            b"WAV2",
            "en",
            "",
            None,
        )
        .unwrap();
        let (_head2, body2) = h2.join().unwrap();
        assert!(String::from_utf8_lossy(&body2).contains("my-whisper-v1"));
        assert_eq!(res2.text, "hello custom");
        assert_eq!(res2.backend, "Custom");
    }

    #[test]
    fn transcribe_deepgram_sends_token_auth_raw_wav_and_parses_nested_json() {
        let (base_url, handle) = spawn_single_http_server(
            "200 OK",
            r#"{"results":{"channels":[{"alternatives":[{"transcript":"hello deepgram"}]}]}}"#,
        );
        let cfg = CloudConfig::default();
        let res = transcribe_cloud_with_endpoints(
            CloudSttProvider::Deepgram,
            &cfg,
            "dg_secret_key",
            b"RAW_WAV_BYTES",
            "en-US",
            "",
            Some(&base_url),
        )
        .expect("deepgram mock request should succeed");

        let (head, body) = handle.join().unwrap();
        let head_lower = head.to_ascii_lowercase();
        assert!(head.starts_with(
            "POST /v1/listen?model=nova-3&smart_format=true&punctuate=true&language=en-US "
        ));
        assert!(head_lower.contains("authorization: token dg_secret_key"));
        assert!(head_lower.contains("content-type: audio/wav"));
        assert_eq!(body, b"RAW_WAV_BYTES");
        assert_eq!(res.text, "hello deepgram");
        assert_eq!(res.backend, "Deepgram");
    }

    #[test]
    fn polish_with_cloud_llm_posts_chat_completion_and_extracts_content() {
        let (base_url, handle) = spawn_single_http_server(
            "200 OK",
            r#"{"choices":[{"message":{"content":"Polished sentence."}}]}"#,
        );
        let cfg = CloudConfig {
            llm_endpoint: format!("{base_url}/chat/completions"),
            ..Default::default()
        };

        let edited = polish_with_cloud_llm(
            &cfg,
            "llm_key_123",
            "polished sentence",
            "Fix capitalization and punctuation.",
            AppCategory::Email,
        )
        .expect("mock llm polish should succeed");

        let (head, body) = handle.join().unwrap();
        assert!(head.starts_with("POST /chat/completions "));
        let json_body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json_body["model"], cfg.llm_model);
        let sys = json_body["messages"][0]["content"].as_str().unwrap();
        assert!(sys.contains("NEVER invent facts"));
        assert_eq!(edited, "Polished sentence.");
    }

    #[test]
    fn cloud_stt_and_llm_handle_http_errors_and_invalid_configs() {
        let mut cfg = CloudConfig::default();
        let err_custom = transcribe_cloud_with_endpoints(
            CloudSttProvider::CustomOpenAiCompat,
            &cfg,
            "key",
            b"WAV",
            "en",
            "",
            None,
        )
        .unwrap_err();
        assert!(matches!(err_custom, EngineError::InvalidResponse(_)));

        let (base_url, handle) = spawn_single_http_server("500 Internal Server Error", "bad");
        let err_http = transcribe_cloud_with_endpoints(
            CloudSttProvider::Groq,
            &cfg,
            "gsk_key",
            b"WAV",
            "en",
            "",
            Some(&base_url),
        )
        .unwrap_err();
        handle.join().unwrap();
        assert!(matches!(err_http, EngineError::Http(_)));

        cfg.llm_endpoint = String::new();
        let err_llm = polish_with_cloud_llm(&cfg, "key", "hi", "fix", AppCategory::General)
            .unwrap_err();
        assert!(matches!(err_llm, EngineError::InvalidResponse(_)));
    }
}
