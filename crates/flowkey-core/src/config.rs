use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::secrets;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PrivacyMode {
    LocalOnly,
    CloudFast,
    #[default]
    HybridAuto,
}

impl PrivacyMode {
    pub fn next(self) -> Self {
        match self {
            Self::LocalOnly => Self::HybridAuto,
            Self::HybridAuto => Self::CloudFast,
            Self::CloudFast => Self::LocalOnly,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LocalOnly => "LOCAL",
            Self::HybridAuto => "HYBRID",
            Self::CloudFast => "CLOUD",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CloudSttProvider {
    #[default]
    Groq,
    OpenAi,
    Deepgram,
    CustomOpenAiCompat,
}

impl CloudSttProvider {
    pub fn secret_key_name(self) -> &'static str {
        match self {
            Self::Groq => secrets::KEY_GROQ,
            Self::OpenAi => secrets::KEY_OPENAI,
            Self::Deepgram => secrets::KEY_DEEPGRAM,
            Self::CustomOpenAiCompat => secrets::KEY_CUSTOM_STT,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Groq => "Groq",
            Self::OpenAi => "OpenAI",
            Self::Deepgram => "Deepgram",
            Self::CustomOpenAiCompat => "Custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FillerLevel {
    Off,
    Light,
    #[default]
    Standard,
    Aggressive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum KeyboardViewMode {
    #[default]
    CompactRescue,
    FullQwerty,
    Symbols,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DictionaryEntry {
    pub term: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnippetEntry {
    pub trigger: String,
    pub expansion: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppStyleRule {
    pub process_contains: String,
    #[serde(default)]
    pub force_lowercase: bool,
    #[serde(default)]
    pub trim_trailing_period: bool,
    #[serde(default)]
    pub disable_fillers: bool,
    #[serde(default)]
    pub strip_trailing_newline: bool,
}

fn default_sidecar_path() -> String {
    "bin/whisper-server.exe".to_string()
}

fn default_models_dir() -> String {
    "models".to_string()
}

fn default_active_model() -> String {
    "ggml-base.en-q5_1.bin".to_string()
}

fn default_threads() -> u8 {
    3
}

fn default_port() -> u16 {
    18432
}

fn default_idle_unload_secs() -> u64 {
    75
}

fn default_language() -> String {
    "en".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LocalEngineConfig {
    #[serde(default = "default_sidecar_path")]
    pub sidecar_path: String,
    #[serde(default = "default_models_dir")]
    pub models_dir: String,
    #[serde(default = "default_active_model")]
    pub active_model: String,
    #[serde(default = "default_threads")]
    pub threads: u8,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_idle_unload_secs")]
    pub idle_unload_secs: u64,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_true")]
    pub vad_enabled: bool,
    #[serde(default)]
    pub silence_stop_ms: u64,
}

impl Default for LocalEngineConfig {
    fn default() -> Self {
        Self {
            sidecar_path: default_sidecar_path(),
            models_dir: default_models_dir(),
            active_model: default_active_model(),
            threads: default_threads(),
            port: default_port(),
            idle_unload_secs: default_idle_unload_secs(),
            language: default_language(),
            vad_enabled: true,
            silence_stop_ms: 0,
        }
    }
}

fn default_groq_model() -> String {
    "whisper-large-v3-turbo".to_string()
}

fn default_openai_model() -> String {
    "gpt-4o-mini-transcribe".to_string()
}

fn default_deepgram_model() -> String {
    "nova-3".to_string()
}

fn default_llm_endpoint() -> String {
    "https://api.groq.com/openai/v1/chat/completions".to_string()
}

fn default_llm_model() -> String {
    "llama-3.3-70b-versatile".to_string()
}

fn default_timeout_ms() -> u64 {
    12000
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CloudConfig {
    #[serde(default)]
    pub provider: CloudSttProvider,
    #[serde(default = "default_groq_model")]
    pub groq_model: String,
    #[serde(default = "default_openai_model")]
    pub openai_model: String,
    #[serde(default = "default_deepgram_model")]
    pub deepgram_model: String,
    #[serde(default)]
    pub custom_base_url: String,
    #[serde(default)]
    pub custom_model: String,
    #[serde(default)]
    pub enable_llm_polish: bool,
    #[serde(default = "default_llm_endpoint")]
    pub llm_endpoint: String,
    #[serde(default = "default_llm_model")]
    pub llm_model: String,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_true")]
    pub fallback_to_local_on_error: bool,
}

impl Default for CloudConfig {
    fn default() -> Self {
        Self {
            provider: CloudSttProvider::default(),
            groq_model: default_groq_model(),
            openai_model: default_openai_model(),
            deepgram_model: default_deepgram_model(),
            custom_base_url: String::new(),
            custom_model: String::new(),
            enable_llm_polish: false,
            llm_endpoint: default_llm_endpoint(),
            llm_model: default_llm_model(),
            timeout_ms: default_timeout_ms(),
            fallback_to_local_on_error: true,
        }
    }
}

fn default_sensitive_processes() -> Vec<String> {
    [
        "1password",
        "bitwarden",
        "keepass",
        "keepassxc",
        "dashlane",
        "lastpass",
        "nordpass",
        "enpass",
        "protonpass",
        "roboform",
        "keypass",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn default_sensitive_title_keywords() -> Vec<String> {
    [
        "password",
        "passphrase",
        "secret",
        "api key",
        "token",
        "credential",
        "ssh",
        "pgp",
        "seed phrase",
        "recovery phrase",
        "ssn",
        "social security",
        "credit card",
        "debit card",
        "cvv",
        "bank",
        "chase",
        "wells fargo",
        "bank of america",
        "citibank",
        "capital one",
        "paypal",
        "venmo",
        "stripe",
        "tax",
        "irs",
        "medical",
        "health portal",
        "mychart",
        "sign in",
        "log in",
        "2fa",
        "authenticator",
        "otp",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PrivacyGuardConfig {
    #[serde(default = "default_true")]
    pub auto_lock_password_fields: bool,
    #[serde(default = "default_true")]
    pub auto_lock_incognito: bool,
    #[serde(default = "default_true")]
    pub skip_history_when_sensitive: bool,
    #[serde(default = "default_true")]
    pub redact_secret_patterns: bool,
    #[serde(default = "default_sensitive_processes")]
    pub sensitive_processes: Vec<String>,
    #[serde(default = "default_sensitive_title_keywords")]
    pub sensitive_title_keywords: Vec<String>,
}

impl Default for PrivacyGuardConfig {
    fn default() -> Self {
        Self {
            auto_lock_password_fields: true,
            auto_lock_incognito: true,
            skip_history_when_sensitive: true,
            redact_secret_patterns: true,
            sensitive_processes: default_sensitive_processes(),
            sensitive_title_keywords: default_sensitive_title_keywords(),
        }
    }
}

fn default_command_wake_prefix() -> String {
    "flow command".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DictationConfig {
    #[serde(default)]
    pub filler_level: FillerLevel,
    #[serde(default = "default_true")]
    pub enable_self_correction: bool,
    #[serde(default = "default_true")]
    pub enable_spoken_formatting: bool,
    #[serde(default = "default_true")]
    pub enable_smart_lists: bool,
    #[serde(default)]
    pub dictionary: Vec<DictionaryEntry>,
    #[serde(default)]
    pub snippets: Vec<SnippetEntry>,
    #[serde(default)]
    pub app_styles: Vec<AppStyleRule>,
    #[serde(default = "default_command_wake_prefix")]
    pub command_wake_prefix: String,
}

impl Default for DictationConfig {
    fn default() -> Self {
        Self {
            filler_level: FillerLevel::default(),
            enable_self_correction: true,
            enable_spoken_formatting: true,
            enable_smart_lists: true,
            dictionary: Vec::new(),
            snippets: Vec::new(),
            app_styles: Vec::new(),
            command_wake_prefix: default_command_wake_prefix(),
        }
    }
}

fn default_space_chatter_ms() -> u64 {
    65
}

fn default_backspace_chatter_ms() -> u64 {
    75
}

fn default_space_stuck_hold_ms() -> u64 {
    380
}

fn default_backspace_max_repeats_per_sec() -> u32 {
    10
}

fn default_backspace_max_burst() -> u32 {
    18
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct KeyRescueConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_space_chatter_ms")]
    pub space_chatter_ms: u64,
    #[serde(default = "default_backspace_chatter_ms")]
    pub backspace_chatter_ms: u64,
    #[serde(default = "default_true")]
    pub space_block_autorepeat: bool,
    #[serde(default = "default_space_stuck_hold_ms")]
    pub space_stuck_hold_ms: u64,
    #[serde(default = "default_backspace_max_repeats_per_sec")]
    pub backspace_max_repeats_per_sec: u32,
    #[serde(default = "default_backspace_max_burst")]
    pub backspace_max_burst: u32,
    #[serde(default)]
    pub extra_debounced_vks: Vec<u16>,
}

impl Default for KeyRescueConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            space_chatter_ms: default_space_chatter_ms(),
            backspace_chatter_ms: default_backspace_chatter_ms(),
            space_block_autorepeat: true,
            space_stuck_hold_ms: default_space_stuck_hold_ms(),
            backspace_max_repeats_per_sec: default_backspace_max_repeats_per_sec(),
            backspace_max_burst: default_backspace_max_burst(),
            extra_debounced_vks: Vec::new(),
        }
    }
}

fn default_hold_to_talk_threshold_ms() -> u64 {
    350
}

fn default_hotkey_mouse_xbutton() -> Option<u8> {
    Some(2)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UiConfig {
    #[serde(default)]
    pub pill_x: Option<i32>,
    #[serde(default)]
    pub pill_y: Option<i32>,
    #[serde(default)]
    pub keyboard_visible_on_start: bool,
    #[serde(default)]
    pub keyboard_mode: KeyboardViewMode,
    #[serde(default = "default_hold_to_talk_threshold_ms")]
    pub hold_to_talk_threshold_ms: u64,
    #[serde(default = "default_hotkey_mouse_xbutton")]
    pub hotkey_mouse_xbutton: Option<u8>,
    #[serde(default)]
    pub sound_cues: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            pill_x: None,
            pill_y: None,
            keyboard_visible_on_start: false,
            keyboard_mode: KeyboardViewMode::default(),
            hold_to_talk_threshold_ms: default_hold_to_talk_threshold_ms(),
            hotkey_mouse_xbutton: default_hotkey_mouse_xbutton(),
            sound_cues: false,
        }
    }
}

fn default_max_entries() -> usize {
    500
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HistoryConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_max_entries")]
    pub max_entries: usize,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_entries: default_max_entries(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct AppConfig {
    #[serde(default)]
    pub privacy_mode: PrivacyMode,
    #[serde(default)]
    pub local: LocalEngineConfig,
    #[serde(default)]
    pub cloud: CloudConfig,
    #[serde(default)]
    pub privacy: PrivacyGuardConfig,
    #[serde(default)]
    pub dictation: DictationConfig,
    #[serde(default)]
    pub input_rescue: KeyRescueConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub history: HistoryConfig,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("config I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("config parse error: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("config serialize error: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("config validation error: {0}")]
    Validation(String),
}

impl AppConfig {
    pub fn default_config_dir() -> PathBuf {
        #[cfg(windows)]
        {
            if let Some(appdata) = std::env::var_os("APPDATA") {
                if !appdata.is_empty() {
                    return PathBuf::from(appdata).join("FlowKey");
                }
            }
            PathBuf::from("FlowKey")
        }

        #[cfg(not(windows))]
        {
            if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
                if !xdg.is_empty() {
                    return PathBuf::from(xdg).join("flowkey");
                }
            }
            if let Some(home) = std::env::var_os("HOME") {
                if !home.is_empty() {
                    return PathBuf::from(home).join(".config").join("flowkey");
                }
            }
            PathBuf::from(".config").join("flowkey")
        }
    }

    pub fn load_from_path(path: &Path) -> Result<Self, ConfigError> {
        let raw = std::fs::read_to_string(path)?;
        let cfg: Self = toml::from_str(&raw)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let body = toml::to_string_pretty(self)?;
        let tmp_path = temp_path_for(path);
        std::fs::write(&tmp_path, body)?;
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if !(1..=16).contains(&self.local.threads) {
            return Err(ConfigError::Validation(format!(
                "local.threads must be between 1 and 16, got {}",
                self.local.threads
            )));
        }
        if self.local.port < 1024 {
            return Err(ConfigError::Validation(format!(
                "local.port must be >= 1024, got {}",
                self.local.port
            )));
        }
        if self.local.idle_unload_secs != 0 && self.local.idle_unload_secs < 10 {
            return Err(ConfigError::Validation(format!(
                "local.idle_unload_secs must be 0 (never) or >= 10, got {}",
                self.local.idle_unload_secs
            )));
        }
        if self.input_rescue.backspace_max_repeats_per_sec < 1 {
            return Err(ConfigError::Validation(
                "input_rescue.backspace_max_repeats_per_sec must be >= 1".to_string(),
            ));
        }
        if self.cloud.timeout_ms < 1000 {
            return Err(ConfigError::Validation(format!(
                "cloud.timeout_ms must be >= 1000, got {}",
                self.cloud.timeout_ms
            )));
        }
        Ok(())
    }
}

fn temp_path_for(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_mode_cycle_and_labels() {
        assert_eq!(PrivacyMode::default(), PrivacyMode::HybridAuto);
        assert_eq!(PrivacyMode::LocalOnly.next(), PrivacyMode::HybridAuto);
        assert_eq!(PrivacyMode::HybridAuto.next(), PrivacyMode::CloudFast);
        assert_eq!(PrivacyMode::CloudFast.next(), PrivacyMode::LocalOnly);

        assert_eq!(PrivacyMode::LocalOnly.label(), "LOCAL");
        assert_eq!(PrivacyMode::HybridAuto.label(), "HYBRID");
        assert_eq!(PrivacyMode::CloudFast.label(), "CLOUD");
    }

    #[test]
    fn cloud_provider_secret_keys_and_labels() {
        assert_eq!(CloudSttProvider::Groq.secret_key_name(), secrets::KEY_GROQ);
        assert_eq!(
            CloudSttProvider::OpenAi.secret_key_name(),
            secrets::KEY_OPENAI
        );
        assert_eq!(
            CloudSttProvider::Deepgram.secret_key_name(),
            secrets::KEY_DEEPGRAM
        );
        assert_eq!(
            CloudSttProvider::CustomOpenAiCompat.secret_key_name(),
            secrets::KEY_CUSTOM_STT
        );
        assert_eq!(CloudSttProvider::Groq.label(), "Groq");
        assert_eq!(CloudSttProvider::OpenAi.label(), "OpenAI");
        assert_eq!(CloudSttProvider::Deepgram.label(), "Deepgram");
        assert_eq!(CloudSttProvider::CustomOpenAiCompat.label(), "Custom");
    }

    #[test]
    fn default_config_is_valid_and_matches_n5030_defaults() {
        let cfg = AppConfig::default();
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.local.threads, 3);
        assert_eq!(cfg.local.port, 18432);
        assert_eq!(cfg.local.idle_unload_secs, 75);
        assert_eq!(cfg.local.active_model, "ggml-base.en-q5_1.bin");
        assert_eq!(cfg.input_rescue.space_chatter_ms, 65);
        assert_eq!(cfg.input_rescue.backspace_chatter_ms, 75);
        assert_eq!(cfg.ui.hotkey_mouse_xbutton, Some(2));
        assert_eq!(cfg.history.max_entries, 500);
        assert!(cfg
            .privacy
            .sensitive_processes
            .contains(&"1password".to_string()));
        assert!(cfg
            .privacy
            .sensitive_title_keywords
            .contains(&"credit card".to_string()));
    }

    #[test]
    fn config_round_trip_atomic_save_and_partial_toml() {
        let dir = std::env::temp_dir().join(format!("flowkey_cfg_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("nested").join("config.toml");

        let mut cfg = AppConfig {
            privacy_mode: PrivacyMode::LocalOnly,
            ..Default::default()
        };
        cfg.local.threads = 4;
        cfg.dictation.dictionary.push(DictionaryEntry {
            term: "FlowKey".to_string(),
            aliases: vec!["flow key".to_string()],
        });
        cfg.save_atomic(&path).expect("save_atomic should succeed");
        assert!(!temp_path_for(&path).exists());

        let loaded = AppConfig::load_from_path(&path).expect("load_from_path should succeed");
        assert_eq!(loaded, cfg);

        // Partial TOML fills missing fields with defaults.
        std::fs::write(&path, "privacy_mode = \"CloudFast\"\n[local]\nthreads = 2\n").unwrap();
        let partial = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(partial.privacy_mode, PrivacyMode::CloudFast);
        assert_eq!(partial.local.threads, 2);
        assert_eq!(partial.local.port, 18432);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_validation_rejects_out_of_range_values() {
        let mut cfg = AppConfig::default();
        cfg.local.threads = 0;
        assert!(cfg.validate().is_err());

        cfg = AppConfig::default();
        cfg.local.threads = 17;
        assert!(cfg.validate().is_err());

        cfg = AppConfig::default();
        cfg.local.port = 80;
        assert!(cfg.validate().is_err());

        cfg = AppConfig::default();
        cfg.local.idle_unload_secs = 5;
        assert!(cfg.validate().is_err());
        cfg.local.idle_unload_secs = 0;
        assert!(cfg.validate().is_ok());

        cfg = AppConfig::default();
        cfg.input_rescue.backspace_max_repeats_per_sec = 0;
        assert!(cfg.validate().is_err());

        cfg = AppConfig::default();
        cfg.cloud.timeout_ms = 500;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn default_config_dir_ends_with_flowkey() {
        let dir = AppConfig::default_config_dir();
        let name = dir.file_name().and_then(|s| s.to_str()).unwrap_or("");
        assert!(name.eq_ignore_ascii_case("flowkey"));
    }

    #[test]
    fn load_from_path_errors_on_missing_and_invalid_files() {
        let missing = std::env::temp_dir().join("flowkey_definitely_missing_12345.toml");
        let _ = std::fs::remove_file(&missing);
        assert!(matches!(
            AppConfig::load_from_path(&missing),
            Err(ConfigError::Io(_))
        ));

        let invalid = std::env::temp_dir().join(format!("flowkey_bad_{}.toml", std::process::id()));
        std::fs::write(&invalid, "privacy_mode = [not valid toml").unwrap();
        assert!(matches!(
            AppConfig::load_from_path(&invalid),
            Err(ConfigError::Parse(_))
        ));
        let _ = std::fs::remove_file(&invalid);
    }

    #[test]
    fn enum_defaults_and_nested_entry_roundtrips() {
        assert_eq!(FillerLevel::default(), FillerLevel::Standard);
        assert_eq!(KeyboardViewMode::default(), KeyboardViewMode::CompactRescue);

        let mut cfg = AppConfig::default();
        cfg.dictation.snippets.push(SnippetEntry {
            trigger: "sig".to_string(),
            expansion: "Best, Rico".to_string(),
        });
        cfg.dictation.app_styles.push(AppStyleRule {
            process_contains: "wt".to_string(),
            force_lowercase: true,
            trim_trailing_period: true,
            disable_fillers: false,
            strip_trailing_newline: true,
        });

        let toml_str = toml::to_string_pretty(&cfg).unwrap();
        let parsed: AppConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed, cfg);
    }
}
