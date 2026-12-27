use flowkey_core::config::{AppConfig, PrivacyMode};
use flowkey_core::privacy::{
    classify_context, contains_secret_pattern, resolve_route, EffectiveRoute, ForegroundContext,
    SensitivityVerdict,
};
use flowkey_core::secrets::{SecretStore, KEY_LLM};

use crate::cloud::{polish_with_cloud_llm, transcribe_cloud_with_endpoints, SttResult};
use crate::error::EngineError;
use crate::sidecar::SidecarManager;

/// Hybrid speech-to-text & LLM rewrite engine with hard privacy air-gap enforcement.
pub struct HybridEngine {
    sidecar: SidecarManager,
    cloud_base_url_override: Option<String>,
}

impl HybridEngine {
    pub fn new(sidecar: SidecarManager) -> Self {
        Self {
            sidecar,
            cloud_base_url_override: None,
        }
    }

    pub fn with_cloud_base_url_override(mut self, url: impl Into<String>) -> Self {
        self.cloud_base_url_override = Some(url.into());
        self
    }

    pub fn sidecar(&self) -> &SidecarManager {
        &self.sidecar
    }

    /// Pre-warms the local Whisper sidecar asynchronously when the current context
    /// will route locally (so model loading overlaps with user speech).
    pub fn prewarm_local_if_needed(
        &self,
        cfg: &AppConfig,
        secrets: &dyn SecretStore,
        ctx: &ForegroundContext,
    ) {
        let verdict = classify_context(ctx, &cfg.privacy);
        let has_key = secrets
            .get(cfg.cloud.provider.secret_key_name())
            .ok()
            .flatten()
            .is_some_and(|k| !k.trim().is_empty());
        let route = resolve_route(cfg.privacy_mode, &verdict, has_key, cfg.cloud.provider);

        if matches!(route, EffectiveRoute::Local { .. }) {
            if let Err(err) = self.sidecar.ensure_started_async() {
                tracing::debug!(error = %err, "local sidecar prewarm skipped/failed");
            }
        }
    }

    /// Transcribes WAV audio bytes using either local sidecar or cloud STT according to
    /// the privacy classifier and mode.
    ///
    /// Hard air-gap guarantee: when `EffectiveRoute::Local` is selected, cloud code is
    /// never invoked and zero outbound network requests are made.
    pub fn transcribe(
        &self,
        wav_bytes: &[u8],
        cfg: &AppConfig,
        secrets: &dyn SecretStore,
        ctx: &ForegroundContext,
        prompt: &str,
    ) -> Result<(SttResult, SensitivityVerdict, EffectiveRoute), EngineError> {
        let verdict = classify_context(ctx, &cfg.privacy);
        let api_key = secrets
            .get(cfg.cloud.provider.secret_key_name())
            .ok()
            .flatten()
            .filter(|k| !k.trim().is_empty());
        let route = resolve_route(
            cfg.privacy_mode,
            &verdict,
            api_key.is_some(),
            cfg.cloud.provider,
        );

        match route {
            EffectiveRoute::Local { .. } => {
                let res = self
                    .sidecar
                    .transcribe_wav(wav_bytes, &cfg.local.language, prompt)?;
                Ok((res, verdict, route))
            }
            EffectiveRoute::Cloud { provider } => {
                let key = api_key.as_deref().ok_or_else(|| {
                    EngineError::MissingApiKey(provider.secret_key_name().to_string())
                })?;

                match transcribe_cloud_with_endpoints(
                    provider,
                    &cfg.cloud,
                    key,
                    wav_bytes,
                    &cfg.local.language,
                    prompt,
                    self.cloud_base_url_override.as_deref(),
                ) {
                    Ok(res) => Ok((res, verdict, route)),
                    Err(err) if cfg.cloud.fallback_to_local_on_error => {
                        tracing::warn!(
                            provider = provider.label(),
                            error = %err,
                            "cloud STT failed; falling back to local Whisper sidecar"
                        );
                        let mut local_res = self.sidecar.transcribe_wav(
                            wav_bytes,
                            &cfg.local.language,
                            prompt,
                        )?;
                        local_res.backend = "Local (Cloud Fallback)".to_string();
                        Ok((local_res, verdict, route))
                    }
                    Err(err) => Err(err),
                }
            }
        }
    }

    /// Rewrites selected text with a cloud LLM only if privacy mode, active context,
    /// secret pattern scanning, and config all permit outbound cloud access.
    pub fn polish_selection(
        &self,
        text: &str,
        instruction: &str,
        cfg: &AppConfig,
        secrets: &dyn SecretStore,
        ctx: &ForegroundContext,
    ) -> Result<String, EngineError> {
        if cfg.privacy_mode == PrivacyMode::LocalOnly {
            return Err(EngineError::PrivacyBlocked(
                "cloud LLM polish is blocked in LocalOnly privacy mode".into(),
            ));
        }

        let verdict = classify_context(ctx, &cfg.privacy);
        if verdict.is_sensitive {
            return Err(EngineError::PrivacyBlocked(
                "cloud LLM polish is blocked for sensitive foreground context".into(),
            ));
        }

        if let Some(pattern) = contains_secret_pattern(text) {
            return Err(EngineError::PrivacyBlocked(format!(
                "cloud LLM polish blocked due to detected secret pattern ({pattern:?})"
            )));
        }

        if !cfg.cloud.enable_llm_polish {
            return Err(EngineError::PrivacyBlocked(
                "cloud LLM polish is disabled in configuration".into(),
            ));
        }

        let api_key = secrets
            .get(KEY_LLM)
            .ok()
            .flatten()
            .filter(|k| !k.trim().is_empty())
            .or_else(|| {
                secrets
                    .get(cfg.cloud.provider.secret_key_name())
                    .ok()
                    .flatten()
                    .filter(|k| !k.trim().is_empty())
            })
            .ok_or_else(|| {
                EngineError::MissingApiKey(cfg.cloud.provider.secret_key_name().to_string())
            })?;

        polish_with_cloud_llm(&cfg.cloud, &api_key, text, instruction, verdict.category)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;

    use flowkey_core::config::CloudSttProvider;
    use flowkey_core::secrets::MemorySecretStore;

    use super::*;
    use crate::sidecar::SidecarConfig;

    fn free_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    fn temp_test_dir(suffix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flowkey-router-test-{}-{}-{suffix}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn create_mock_sidecar_script(dir: &Path) -> (PathBuf, PathBuf) {
        let script_path = dir.join("mock_sidecar.py");
        let model_path = dir.join("ggml-base.en-q5_1.bin");
        fs::write(&model_path, b"model").unwrap();

        let script = r#"#!/usr/bin/env python3
import http.server
import json
import sys

args = sys.argv[1:]
host = "127.0.0.1"
port = 18432
i = 0
while i < len(args):
    if args[i] == "--host":
        host = args[i + 1]
        i += 2
    elif args[i] == "--port":
        port = int(args[i + 1])
        i += 2
    else:
        i += 1

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass
    def do_GET(self):
        if self.path == "/health":
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b'{"status":"ok"}')
        else:
            self.send_response(404)
            self.end_headers()
    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        if length > 0:
            self.rfile.read(length)
        if self.path == "/inference":
            data = json.dumps({"text": "local sidecar transcript"}).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        else:
            self.send_response(404)
            self.end_headers()

http.server.ThreadingHTTPServer((host, port), Handler).serve_forever()
"#;
        fs::write(&script_path, script).unwrap();
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&script_path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script_path, perms).unwrap();
        }
        (script_path, model_path)
    }

    fn spawn_counting_cloud_server(
        status: &str,
        body: &str,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hit_count = Arc::new(AtomicUsize::new(0));
        let hit_clone = Arc::clone(&hit_count);
        let status = status.to_string();
        let body = body.to_string();

        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                hit_clone.fetch_add(1, Ordering::SeqCst);
                let mut stream = stream;
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        (format!("http://{addr}"), hit_count)
    }

    fn safe_context() -> ForegroundContext {
        ForegroundContext {
            process_name: "notepad.exe".to_string(),
            window_title: "Notes - Notepad".to_string(),
            control_name: "Text Editor".to_string(),
            automation_id: "editor".to_string(),
            is_password_field: false,
            ..Default::default()
        }
    }

    #[test]
    fn local_only_air_gap_makes_zero_cloud_requests() {
        let dir = temp_test_dir("airgap-localonly");
        let (exe, model) = create_mock_sidecar_script(&dir);
        let (cloud_url, cloud_hits) =
            spawn_counting_cloud_server("200 OK", r#"{"text":"should never run"}"#);

        let sidecar = SidecarManager::new(SidecarConfig {
            executable_path: exe,
            model_path: model,
            port: free_port(),
            ..Default::default()
        });
        let engine = HybridEngine::new(sidecar).with_cloud_base_url_override(cloud_url);

        let cfg = AppConfig {
            privacy_mode: PrivacyMode::LocalOnly,
            ..Default::default()
        };
        let secrets = MemorySecretStore::new();
        secrets
            .set(CloudSttProvider::Groq.secret_key_name(), "gsk_valid")
            .unwrap();

        let (res, _verdict, route) = engine
            .transcribe(b"RIFF", &cfg, &secrets, &safe_context(), "")
            .expect("local transcription should succeed");

        assert_eq!(cloud_hits.load(Ordering::SeqCst), 0);
        assert!(matches!(route, EffectiveRoute::Local { .. }));
        assert_eq!(res.text, "local sidecar transcript");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sensitive_context_air_gap_blocks_cloud_even_in_cloud_fast_mode() {
        let dir = temp_test_dir("airgap-sensitive");
        let (exe, model) = create_mock_sidecar_script(&dir);
        let (cloud_url, cloud_hits) =
            spawn_counting_cloud_server("200 OK", r#"{"text":"cloud leak"}"#);

        let sidecar = SidecarManager::new(SidecarConfig {
            executable_path: exe,
            model_path: model,
            port: free_port(),
            ..Default::default()
        });
        let engine = HybridEngine::new(sidecar).with_cloud_base_url_override(cloud_url);

        let cfg = AppConfig {
            privacy_mode: PrivacyMode::CloudFast,
            ..Default::default()
        };
        let secrets = MemorySecretStore::new();
        secrets
            .set(CloudSttProvider::Groq.secret_key_name(), "gsk_valid")
            .unwrap();

        let mut ctx = safe_context();
        ctx.is_password_field = true;

        let (res, verdict, route) = engine
            .transcribe(b"RIFF", &cfg, &secrets, &ctx, "")
            .expect("sensitive local fallback should succeed");

        assert_eq!(cloud_hits.load(Ordering::SeqCst), 0);
        assert!(verdict.is_sensitive);
        assert!(matches!(
            route,
            EffectiveRoute::Local {
                forced_by_privacy: true,
                ..
            }
        ));
        assert_eq!(res.text, "local sidecar transcript");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hybrid_auto_routes_safe_context_to_cloud_when_key_present() {
        let dir = temp_test_dir("hybrid-cloud");
        let (exe, model) = create_mock_sidecar_script(&dir);
        let (cloud_url, cloud_hits) =
            spawn_counting_cloud_server("200 OK", r#"{"text":"cloud fast result"}"#);

        let sidecar = SidecarManager::new(SidecarConfig {
            executable_path: exe,
            model_path: model,
            port: free_port(),
            ..Default::default()
        });
        let engine = HybridEngine::new(sidecar).with_cloud_base_url_override(cloud_url);

        let cfg = AppConfig {
            privacy_mode: PrivacyMode::HybridAuto,
            ..Default::default()
        };
        let secrets = MemorySecretStore::new();
        secrets
            .set(CloudSttProvider::Groq.secret_key_name(), "gsk_valid")
            .unwrap();

        let (res, verdict, route) = engine
            .transcribe(b"RIFF", &cfg, &secrets, &safe_context(), "")
            .expect("cloud transcription should succeed");

        assert_eq!(cloud_hits.load(Ordering::SeqCst), 1);
        assert!(!verdict.is_sensitive);
        assert!(matches!(route, EffectiveRoute::Cloud { .. }));
        assert!(!engine.sidecar().is_running());
        assert_eq!(res.text, "cloud fast result");
        assert_eq!(res.backend, "Groq");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cloud_error_falls_back_to_local_when_enabled() {
        let dir = temp_test_dir("cloud-fallback");
        let (exe, model) = create_mock_sidecar_script(&dir);
        let (cloud_url, cloud_hits) =
            spawn_counting_cloud_server("500 Internal Server Error", r#"{"error":"boom"}"#);

        let sidecar = SidecarManager::new(SidecarConfig {
            executable_path: exe,
            model_path: model,
            port: free_port(),
            ..Default::default()
        });
        let engine = HybridEngine::new(sidecar).with_cloud_base_url_override(cloud_url);

        let mut cfg = AppConfig {
            privacy_mode: PrivacyMode::HybridAuto,
            ..Default::default()
        };
        cfg.cloud.fallback_to_local_on_error = true;
        let secrets = MemorySecretStore::new();
        secrets
            .set(CloudSttProvider::Groq.secret_key_name(), "gsk_valid")
            .unwrap();

        let (res, _verdict, _route) = engine
            .transcribe(b"RIFF", &cfg, &secrets, &safe_context(), "")
            .expect("cloud fallback to local should succeed");

        assert_eq!(cloud_hits.load(Ordering::SeqCst), 1);
        assert_eq!(res.text, "local sidecar transcript");
        assert_eq!(res.backend, "Local (Cloud Fallback)");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cloud_error_propagates_when_fallback_disabled() {
        let dir = temp_test_dir("no-fallback");
        let (exe, model) = create_mock_sidecar_script(&dir);
        let (cloud_url, _hits) =
            spawn_counting_cloud_server("502 Bad Gateway", "upstream down");

        let sidecar = SidecarManager::new(SidecarConfig {
            executable_path: exe,
            model_path: model,
            port: free_port(),
            ..Default::default()
        });
        let engine = HybridEngine::new(sidecar).with_cloud_base_url_override(cloud_url);

        let mut cfg = AppConfig {
            privacy_mode: PrivacyMode::CloudFast,
            ..Default::default()
        };
        cfg.cloud.fallback_to_local_on_error = false;
        let secrets = MemorySecretStore::new();
        secrets
            .set(CloudSttProvider::Groq.secret_key_name(), "gsk_valid")
            .unwrap();

        let err = engine
            .transcribe(b"RIFF", &cfg, &secrets, &safe_context(), "")
            .unwrap_err();
        assert!(matches!(err, EngineError::Http(_)));
        assert!(!engine.sidecar().is_running());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn polish_selection_enforces_privacy_and_secret_pattern_blocks() {
        let dir = temp_test_dir("polish-guards");
        let sidecar = SidecarManager::new(SidecarConfig {
            executable_path: dir.join("missing"),
            model_path: dir.join("missing.bin"),
            ..Default::default()
        });
        let engine = HybridEngine::new(sidecar);
        let secrets = MemorySecretStore::new();
        secrets
            .set(CloudSttProvider::Groq.secret_key_name(), "gsk_valid")
            .unwrap();

        let mut cfg = AppConfig::default();
        cfg.cloud.enable_llm_polish = true;

        // 1. LocalOnly blocks LLM polish
        cfg.privacy_mode = PrivacyMode::LocalOnly;
        assert!(matches!(
            engine.polish_selection("hello world", "fix", &cfg, &secrets, &safe_context()),
            Err(EngineError::PrivacyBlocked(_))
        ));

        // 2. Sensitive context blocks LLM polish
        cfg.privacy_mode = PrivacyMode::HybridAuto;
        let sensitive_ctx = ForegroundContext {
            window_title: "1Password Vault".to_string(),
            ..safe_context()
        };
        assert!(matches!(
            engine.polish_selection("hello world", "fix", &cfg, &secrets, &sensitive_ctx),
            Err(EngineError::PrivacyBlocked(_))
        ));

        // 3. Secret pattern inside selected text blocks LLM polish
        assert!(matches!(
            engine.polish_selection(
                "my token is ghp_1234567890abcdef1234567890abcdef1234",
                "fix",
                &cfg,
                &secrets,
                &safe_context()
            ),
            Err(EngineError::PrivacyBlocked(_))
        ));

        // 4. Disabled enable_llm_polish blocks LLM polish
        cfg.cloud.enable_llm_polish = false;
        assert!(matches!(
            engine.polish_selection("hello world", "fix", &cfg, &secrets, &safe_context()),
            Err(EngineError::PrivacyBlocked(_))
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn polish_selection_succeeds_on_safe_text_when_enabled() {
        let dir = temp_test_dir("polish-ok");
        let (llm_base, llm_hits) = spawn_counting_cloud_server(
            "200 OK",
            r#"{"choices":[{"message":{"content":"Meeting moved to 3 PM."}}]}"#,
        );
        let sidecar = SidecarManager::new(SidecarConfig::default());
        let engine = HybridEngine::new(sidecar);
        let secrets = MemorySecretStore::new();
        secrets.set(KEY_LLM, "llm_key").unwrap();

        let mut cfg = AppConfig {
            privacy_mode: PrivacyMode::HybridAuto,
            ..Default::default()
        };
        cfg.cloud.enable_llm_polish = true;
        cfg.cloud.llm_endpoint = format!("{llm_base}/chat/completions");

        let out = engine
            .polish_selection(
                "meeting moved to 3 pm",
                "Capitalize properly",
                &cfg,
                &secrets,
                &safe_context(),
            )
            .expect("safe polish should succeed");

        assert_eq!(llm_hits.load(Ordering::SeqCst), 1);
        assert_eq!(out, "Meeting moved to 3 PM.");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prewarm_local_if_needed_starts_sidecar_only_when_routing_local() {
        let dir = temp_test_dir("prewarm");
        let (exe, model) = create_mock_sidecar_script(&dir);

        let sidecar = SidecarManager::new(SidecarConfig {
            executable_path: exe,
            model_path: model,
            port: free_port(),
            ..Default::default()
        });
        let engine = HybridEngine::new(sidecar);
        let secrets = MemorySecretStore::new();
        secrets
            .set(CloudSttProvider::Groq.secret_key_name(), "gsk_valid")
            .unwrap();

        let mut cfg = AppConfig {
            privacy_mode: PrivacyMode::HybridAuto,
            ..Default::default()
        };
        // Safe + key present -> Cloud route -> should NOT prewarm local sidecar
        engine.prewarm_local_if_needed(&cfg, &secrets, &safe_context());
        assert!(!engine.sidecar().is_running());

        // LocalOnly -> Local route -> MUST prewarm local sidecar
        cfg.privacy_mode = PrivacyMode::LocalOnly;
        engine.prewarm_local_if_needed(&cfg, &secrets, &safe_context());
        assert!(engine.sidecar().is_running());

        engine.sidecar().shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
