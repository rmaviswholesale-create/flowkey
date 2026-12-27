use serde::{Deserialize, Serialize};

use crate::config::PrivacyMode;
use crate::privacy::EffectiveRoute;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AppState {
    #[default]
    Idle,
    Recording {
        started_at_ms: u64,
        hold_mode: bool,
    },
    Transcribing {
        route: EffectiveRoute,
    },
    Injecting,
    ErrorToast {
        message: String,
        expires_at_ms: u64,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStats {
    pub words_today: u64,
    pub local_requests: u64,
    pub cloud_requests: u64,
    pub privacy_auto_locks: u64,
    pub blocked_space_chatter: u64,
    pub blocked_backspace_chatter: u64,
    pub blocked_stuck_repeats: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PillStateSnapshot {
    pub app_state: AppState,
    pub privacy_mode: PrivacyMode,
    pub sensitive_active: bool,
    pub sensitive_reason: Option<String>,
    pub keyboard_visible: bool,
    pub command_mode: bool,
    pub rms_level: f32,
    pub sidecar_loaded: bool,
    pub toast_text: Option<String>,
    pub active_model: String,
    pub stats: SessionStats,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CloudSttProvider;

    #[test]
    fn state_defaults_and_transitions() {
        let snap = PillStateSnapshot::default();
        assert_eq!(snap.app_state, AppState::Idle);
        assert_eq!(snap.privacy_mode, PrivacyMode::HybridAuto);
        assert!(!snap.sensitive_active);
        assert_eq!(snap.stats.words_today, 0);

        let transcribing = AppState::Transcribing {
            route: EffectiveRoute::Cloud {
                provider: CloudSttProvider::Groq,
            },
        };
        assert_ne!(transcribing, AppState::Idle);
    }

    #[test]
    fn pill_state_snapshot_serde_roundtrip() {
        let snap = PillStateSnapshot {
            app_state: AppState::Recording {
                started_at_ms: 12345,
                hold_mode: true,
            },
            privacy_mode: PrivacyMode::CloudFast,
            sensitive_active: true,
            sensitive_reason: Some("password field".to_string()),
            keyboard_visible: true,
            command_mode: false,
            rms_level: 0.42,
            sidecar_loaded: true,
            toast_text: Some("Saved".to_string()),
            active_model: "ggml-base.en-q5_1.bin".to_string(),
            stats: SessionStats {
                words_today: 100,
                local_requests: 3,
                cloud_requests: 7,
                privacy_auto_locks: 1,
                blocked_space_chatter: 5,
                blocked_backspace_chatter: 2,
                blocked_stuck_repeats: 1,
            },
        };
        let json = serde_json::to_string(&snap).unwrap();
        let decoded: PillStateSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, snap);
    }

    #[test]
    fn error_toast_and_injecting_states() {
        let err = AppState::ErrorToast {
            message: "Mic unavailable".to_string(),
            expires_at_ms: 99999,
        };
        assert_ne!(err, AppState::Injecting);
    }
}
