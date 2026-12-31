use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::cloud::SttResult;
use crate::error::EngineError;
use crate::multipart::MultipartBuilder;

/// Detected x86/x86_64 SIMD features used to select a safe sidecar binary profile.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CpuCapabilities {
    pub sse42: bool,
    pub avx: bool,
    pub avx2: bool,
    pub fma: bool,
    pub bmi2: bool,
    pub recommended_profile: &'static str,
}

/// Detects CPU SIMD capabilities at runtime without executing illegal instructions on N5030.
pub fn detect_cpu_capabilities() -> CpuCapabilities {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        let sse42 = std::arch::is_x86_feature_detected!("sse4.2");
        let avx = std::arch::is_x86_feature_detected!("avx");
        let avx2 = std::arch::is_x86_feature_detected!("avx2");
        let fma = std::arch::is_x86_feature_detected!("fma");
        let bmi2 = std::arch::is_x86_feature_detected!("bmi2");
        let recommended_profile = if !avx2 {
            "n5030-sse42"
        } else {
            "universal-avx2"
        };
        CpuCapabilities {
            sse42,
            avx,
            avx2,
            fma,
            bmi2,
            recommended_profile,
        }
    }

    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        CpuCapabilities {
            sse42: false,
            avx: false,
            avx2: false,
            fma: false,
            bmi2: false,
            recommended_profile: "n5030-sse42",
        }
    }
}

/// Configuration for the local `whisper-server` HTTP sidecar process.
#[derive(Debug, Clone)]
pub struct SidecarConfig {
    pub executable_path: PathBuf,
    pub model_path: PathBuf,
    pub host: String,
    pub port: u16,
    pub threads: u8,
    pub idle_unload_secs: u64,
    pub extra_args: Vec<String>,
}

impl Default for SidecarConfig {
    fn default() -> Self {
        Self {
            executable_path: PathBuf::from("bin/whisper-server.exe"),
            model_path: PathBuf::from("models/ggml-base.en-q5_1.bin"),
            host: "127.0.0.1".to_string(),
            port: 18432,
            threads: 3,
            idle_unload_secs: 75,
            extra_args: Vec::new(),
        }
    }
}

/// Callback invoked immediately after spawning the sidecar child process with its OS PID.
///
/// On Windows, this allows attaching the child to a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object.
pub type OnSpawnCallback = Arc<dyn Fn(u32) + Send + Sync>;

struct SidecarState {
    config: SidecarConfig,
    child: Option<Child>,
    last_used: Instant,
    on_spawn: Option<OnSpawnCallback>,
}

/// Lifecycle manager for the local `whisper-server` sidecar process.
pub struct SidecarManager {
    state: Mutex<SidecarState>,
}

impl SidecarManager {
    pub fn new(config: SidecarConfig) -> Self {
        Self {
            state: Mutex::new(SidecarState {
                config,
                child: None,
                last_used: Instant::now(),
                on_spawn: None,
            }),
        }
    }

    pub fn with_on_spawn(self, cb: OnSpawnCallback) -> Self {
        {
            let mut guard = self.state.lock().expect("sidecar mutex poisoned");
            guard.on_spawn = Some(cb);
        }
        self
    }

    pub fn is_running(&self) -> bool {
        let mut guard = self.state.lock().expect("sidecar mutex poisoned");
        Self::is_child_alive_locked(&mut guard)
    }

    pub fn base_url(&self) -> String {
        let guard = self.state.lock().expect("sidecar mutex poisoned");
        format_base_url(&guard.config.host, guard.config.port)
    }

    pub fn update_config(&self, config: SidecarConfig) {
        let mut guard = self.state.lock().expect("sidecar mutex poisoned");
        guard.config = config;
    }

    /// Ensures the sidecar process is running without blocking on model load.
    pub fn ensure_started_async(&self) -> Result<(), EngineError> {
        let (pid, on_spawn) = {
            let mut guard = self.state.lock().expect("sidecar mutex poisoned");
            if Self::is_child_alive_locked(&mut guard) {
                guard.last_used = Instant::now();
                return Ok(());
            }

            let cfg = &guard.config;
            if !is_loopback_host(&cfg.host) {
                return Err(EngineError::SidecarStartup(format!(
                    "refusing non-loopback sidecar host '{}'; only 127.0.0.1, ::1, or localhost is allowed",
                    cfg.host
                )));
            }

            if !cfg.executable_path.exists() {
                return Err(EngineError::SidecarNotFound(
                    cfg.executable_path.display().to_string(),
                ));
            }

            if !cfg.model_path.exists() {
                return Err(EngineError::ModelNotFound(
                    cfg.model_path.display().to_string(),
                ));
            }

            let mut cmd = Command::new(&cfg.executable_path);
            cmd.arg("--host")
                .arg(&cfg.host)
                .arg("--port")
                .arg(cfg.port.to_string())
                .arg("--model")
                .arg(&cfg.model_path)
                .arg("--threads")
                .arg(cfg.threads.max(1).to_string())
                .arg("--suppress-nst")
                .args(&cfg.extra_args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());

            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }

            let child = cmd.spawn().map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    EngineError::SidecarNotFound(cfg.executable_path.display().to_string())
                } else {
                    EngineError::SidecarStartup(format!(
                        "failed to spawn {}: {err}",
                        cfg.executable_path.display()
                    ))
                }
            })?;

            let pid = child.id();
            guard.child = Some(child);
            guard.last_used = Instant::now();
            (pid, guard.on_spawn.clone())
        };

        if let Some(cb) = on_spawn {
            cb(pid);
        }

        Ok(())
    }

    /// Polls `GET /health` until HTTP 200 with `"ok"` in the body or `timeout` elapses.
    pub fn wait_ready(&self, timeout: Duration) -> Result<(), EngineError> {
        let deadline = Instant::now() + timeout;
        let health_url = format!("{}/health", self.base_url());

        loop {
            {
                let mut guard = self.state.lock().expect("sidecar mutex poisoned");
                if let Some(ref mut child) = guard.child {
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            guard.child = None;
                            return Err(EngineError::SidecarStartup(format!(
                                "sidecar exited prematurely with status {status}"
                            )));
                        }
                        Ok(None) => {}
                        Err(err) => {
                            guard.child = None;
                            return Err(EngineError::SidecarStartup(format!(
                                "failed to poll sidecar status: {err}"
                            )));
                        }
                    }
                }
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            let probe_timeout = remaining
                .min(Duration::from_millis(500))
                .max(Duration::from_millis(50));

            let agent = ureq::AgentBuilder::new().timeout(probe_timeout).build();
            match agent.get(&health_url).call() {
                Ok(resp) if resp.status() == 200 => {
                    let body = resp.into_string().unwrap_or_default();
                    if body.to_ascii_lowercase().contains("ok") {
                        return Ok(());
                    }
                }
                Ok(_)
                | Err(ureq::Error::Status(503, _))
                | Err(ureq::Error::Transport(_)) => {
                    // Still starting up or loading model into RAM.
                }
                Err(ureq::Error::Status(code, resp)) => {
                    let body = resp.into_string().unwrap_or_default();
                    return Err(EngineError::SidecarStartup(format!(
                        "unexpected /health status {code}: {body}"
                    )));
                }
            }

            let now = Instant::now();
            if now >= deadline {
                return Err(EngineError::SidecarStartup(format!(
                    "sidecar health check timed out after {} ms",
                    timeout.as_millis()
                )));
            }

            let sleep_for = Duration::from_millis(40).min(deadline.saturating_duration_since(now));
            std::thread::sleep(sleep_for);
        }
    }

    /// Transcribes in-memory WAV bytes via the local `whisper-server` `/inference` endpoint.
    pub fn transcribe_wav(
        &self,
        wav_bytes: &[u8],
        language: &str,
        prompt: &str,
    ) -> Result<SttResult, EngineError> {
        self.ensure_started_async()?;
        self.wait_ready(Duration::from_secs(30))?;

        let start = Instant::now();
        let mut mp = MultipartBuilder::new();
        mp.add_file("file", "audio.wav", "audio/wav", wav_bytes);
        mp.add_text("response_format", "json");
        mp.add_text("temperature", "0.0");
        mp.add_text("temperature_inc", "0.2");
        if !language.is_empty() {
            mp.add_text("language", language);
        }
        if !prompt.is_empty() {
            mp.add_text("prompt", prompt);
            mp.add_text("carry_initial_prompt", "true");
        } else {
            mp.add_text("carry_initial_prompt", "true");
        }
        mp.add_text("suppress_nst", "true");

        let (content_type, body) = mp.finish();
        let url = format!("{}/inference", self.base_url());
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(120))
            .build();

        let resp = match agent
            .post(&url)
            .set("Content-Type", &content_type)
            .send_bytes(&body)
        {
            Ok(resp) => resp,
            Err(ureq::Error::Status(code, resp)) => {
                let err_body = resp.into_string().unwrap_or_default();
                return Err(EngineError::Http(format!(
                    "sidecar /inference HTTP {code}: {err_body}"
                )));
            }
            Err(ureq::Error::Transport(t)) => {
                return Err(EngineError::Http(format!(
                    "sidecar /inference transport error: {t}"
                )));
            }
        };

        let json: serde_json::Value = resp
            .into_json()
            .map_err(|e| EngineError::InvalidResponse(format!("invalid JSON from sidecar: {e}")))?;

        let text = json
            .get("text")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                EngineError::InvalidResponse("sidecar response missing 'text' field".into())
            })?
            .trim()
            .to_string();

        {
            let mut guard = self.state.lock().expect("sidecar mutex poisoned");
            guard.last_used = Instant::now();
        }

        Ok(SttResult {
            text,
            latency_ms: start.elapsed().as_millis() as u64,
            backend: "Local (Whisper SSE4.2)".to_string(),
        })
    }

    /// Updates the configured model path and hot-loads it via `/load` if the sidecar is running.
    pub fn switch_model(&self, model_path: &Path) -> Result<(), EngineError> {
        if !model_path.exists() {
            return Err(EngineError::ModelNotFound(model_path.display().to_string()));
        }

        let running = {
            let mut guard = self.state.lock().expect("sidecar mutex poisoned");
            guard.config.model_path = model_path.to_path_buf();
            Self::is_child_alive_locked(&mut guard)
        };

        if !running {
            return Ok(());
        }

        let mut mp = MultipartBuilder::new();
        mp.add_text("model", &model_path.to_string_lossy());
        let (content_type, body) = mp.finish();

        let url = format!("{}/load", self.base_url());
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(60))
            .build();

        match agent
            .post(&url)
            .set("Content-Type", &content_type)
            .send_bytes(&body)
        {
            Ok(_) => {
                let mut guard = self.state.lock().expect("sidecar mutex poisoned");
                guard.last_used = Instant::now();
                Ok(())
            }
            Err(ureq::Error::Status(code, resp)) => {
                let err_body = resp.into_string().unwrap_or_default();
                Err(EngineError::Http(format!(
                    "sidecar /load HTTP {code}: {err_body}"
                )))
            }
            Err(ureq::Error::Transport(t)) => Err(EngineError::Http(format!(
                "sidecar /load transport error: {t}"
            ))),
        }
    }

    /// Unloads (kills) the sidecar process if it has been idle for at least `idle_unload_secs`.
    ///
    /// Returns `true` if a running sidecar process was terminated.
    pub fn check_idle_unload(&self, now: Instant) -> bool {
        let mut guard = self.state.lock().expect("sidecar mutex poisoned");
        let idle_secs = guard.config.idle_unload_secs;
        if idle_secs == 0 {
            return false;
        }

        if !Self::is_child_alive_locked(&mut guard) {
            return false;
        }

        let idle_duration = now.checked_duration_since(guard.last_used);
        if idle_duration.is_some_and(|d| d >= Duration::from_secs(idle_secs)) {
            if let Some(mut child) = guard.child.take() {
                let _ = child.kill();
                let _ = child.wait();
                return true;
            }
        }

        false
    }

    /// Terminates the sidecar process cleanly if it is running.
    pub fn shutdown(&self) {
        let mut guard = self.state.lock().expect("sidecar mutex poisoned");
        if let Some(mut child) = guard.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn is_child_alive_locked(guard: &mut SidecarState) -> bool {
        match guard.child {
            Some(ref mut child) => match child.try_wait() {
                Ok(None) => true,
                Ok(Some(_)) | Err(_) => {
                    guard.child = None;
                    false
                }
            },
            None => false,
        }
    }
}

impl Drop for SidecarManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    trimmed == "127.0.0.1"
        || trimmed == "::1"
        || trimmed == "[::1]"
        || trimmed.eq_ignore_ascii_case("localhost")
}

fn format_base_url(host: &str, port: u16) -> String {
    let trimmed = host.trim();
    if trimmed == "::1" {
        format!("http://[::1]:{port}")
    } else {
        format!("http://{trimmed}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::net::TcpListener;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    fn free_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    fn temp_test_dir(suffix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flowkey-sidecar-test-{}-{}-{suffix}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_mock_python_sidecar(dir: &Path) -> (PathBuf, PathBuf) {
        let script_path = dir.join("mock_whisper_server.py");
        let model_path = dir.join("ggml-base.en-q5_1.bin");
        fs::write(&model_path, b"fake-model").unwrap();

        let script = r#"#!/usr/bin/env python3
import http.server
import json
import sys
import time

args = sys.argv[1:]
host = "127.0.0.1"
port = 18432
model = ""
i = 0
while i < len(args):
    if args[i] == "--host" and i + 1 < len(args):
        host = args[i + 1]
        i += 2
    elif args[i] == "--port" and i + 1 < len(args):
        port = int(args[i + 1])
        i += 2
    elif args[i] == "--model" and i + 1 < len(args):
        model = args[i + 1]
        i += 2
    else:
        i += 1

start_time = time.monotonic()

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def do_GET(self):
        if self.path == "/health":
            if time.monotonic() - start_time < 0.08:
                self.send_response(503)
                self.end_headers()
                self.wfile.write(b'{"status":"loading"}')
            else:
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"status":"ok"}')
        else:
            self.send_response(404)
            self.end_headers()

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length) if length > 0 else b""
        if self.path == "/inference":
            has_audio = b'filename="audio.wav"' in body
            has_nst = b'suppress_nst' in body
            resp = {"text": f"mock local ok audio={has_audio} nst={has_nst}"}
            encoded = json.dumps(resp).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(encoded)))
            self.end_headers()
            self.wfile.write(encoded)
        elif self.path == "/load":
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b'{"status":"loaded"}')
        else:
            self.send_response(404)
            self.end_headers()

server = http.server.ThreadingHTTPServer((host, port), Handler)
server.serve_forever()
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

    #[test]
    fn detect_cpu_capabilities_sets_consistent_profile() {
        let caps = detect_cpu_capabilities();
        if caps.avx2 {
            assert_eq!(caps.recommended_profile, "universal-avx2");
        } else {
            assert_eq!(caps.recommended_profile, "n5030-sse42");
        }
    }

    #[test]
    fn sidecar_rejects_non_loopback_hosts() {
        let dir = temp_test_dir("non-loopback");
        let (exe, model) = write_mock_python_sidecar(&dir);
        let cfg = SidecarConfig {
            executable_path: exe,
            model_path: model,
            host: "0.0.0.0".to_string(),
            port: free_port(),
            ..Default::default()
        };
        let mgr = SidecarManager::new(cfg);
        let err = mgr.ensure_started_async().unwrap_err();
        assert!(matches!(err, EngineError::SidecarStartup(_)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidecar_reports_missing_executable_and_missing_model() {
        let dir = temp_test_dir("missing");
        let missing_exe = SidecarConfig {
            executable_path: dir.join("does-not-exist"),
            model_path: dir.join("model.bin"),
            ..Default::default()
        };
        assert!(matches!(
            SidecarManager::new(missing_exe).ensure_started_async(),
            Err(EngineError::SidecarNotFound(_))
        ));

        let exe = dir.join("fake-exe");
        fs::write(&exe, b"#!/bin/sh\nsleep 1\n").unwrap();
        let missing_model = SidecarConfig {
            executable_path: exe,
            model_path: dir.join("missing-model.bin"),
            ..Default::default()
        };
        assert!(matches!(
            SidecarManager::new(missing_model).ensure_started_async(),
            Err(EngineError::ModelNotFound(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn sidecar_lifecycle_health_inference_switch_model_and_idle_unload() {
        let dir = temp_test_dir("lifecycle");
        let (exe, model) = write_mock_python_sidecar(&dir);
        let alt_model = dir.join("ggml-tiny.en-q5_1.bin");
        fs::write(&alt_model, b"fake-tiny-model").unwrap();

        let port = free_port();
        let spawned_pid = Arc::new(AtomicU32::new(0));
        let spawned_pid_clone = Arc::clone(&spawned_pid);

        let mgr = SidecarManager::new(SidecarConfig {
            executable_path: exe,
            model_path: model,
            host: "127.0.0.1".to_string(),
            port,
            threads: 3,
            idle_unload_secs: 60,
            extra_args: vec![],
        })
        .with_on_spawn(Arc::new(move |pid| {
            spawned_pid_clone.store(pid, Ordering::SeqCst);
        }));

        assert!(!mgr.is_running());
        let res = mgr
            .transcribe_wav(b"RIFFWAVE", "en", "FlowKey, IdeaPad")
            .expect("mock sidecar transcription should succeed");
        assert!(mgr.is_running());
        assert_ne!(spawned_pid.load(Ordering::SeqCst), 0);
        assert!(res.text.contains("mock local ok"));
        assert!(res.text.contains("audio=True"));
        assert!(res.text.contains("nst=True"));

        // Hot-switch model while running
        mgr.switch_model(&alt_model)
            .expect("switch_model should succeed");

        // Not idle yet at +10s
        let not_yet = Instant::now() + Duration::from_secs(10);
        assert!(!mgr.check_idle_unload(not_yet));
        assert!(mgr.is_running());

        // Idle past 60s -> must kill child and return true
        let expired = Instant::now() + Duration::from_secs(61);
        assert!(mgr.check_idle_unload(expired));
        assert!(!mgr.is_running());

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn sidecar_wait_ready_fails_fast_on_premature_exit_and_drop_cleans_up() {
        let dir = temp_test_dir("exit-drop");
        let model = dir.join("model.bin");
        fs::write(&model, b"model").unwrap();

        let exit_script = dir.join("exit_immediately.sh");
        fs::write(&exit_script, "#!/bin/sh\nexit 1\n").unwrap();
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&exit_script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&exit_script, perms).unwrap();
        }

        let mgr_fail = SidecarManager::new(SidecarConfig {
            executable_path: exit_script,
            model_path: model.clone(),
            port: free_port(),
            ..Default::default()
        });
        mgr_fail.ensure_started_async().unwrap();
        let err = mgr_fail.wait_ready(Duration::from_secs(5)).unwrap_err();
        assert!(matches!(err, EngineError::SidecarStartup(_)));

        let (exe, _) = write_mock_python_sidecar(&dir);
        let mgr_drop = SidecarManager::new(SidecarConfig {
            executable_path: exe,
            model_path: model,
            host: "::1".to_string(),
            port: free_port(),
            ..Default::default()
        });
        assert!(mgr_drop.base_url().starts_with("http://[::1]:"));
        mgr_drop.update_config(SidecarConfig {
            executable_path: dir.join("mock_whisper_server.py"),
            model_path: dir.join("model.bin"),
            host: "127.0.0.1".to_string(),
            port: free_port(),
            ..Default::default()
        });
        mgr_drop.ensure_started_async().unwrap();
        assert!(mgr_drop.is_running());
        drop(mgr_drop);

        let _ = fs::remove_dir_all(&dir);
    }
}
