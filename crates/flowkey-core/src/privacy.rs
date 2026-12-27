use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::config::{CloudSttProvider, PrivacyGuardConfig, PrivacyMode};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForegroundContext {
    pub process_name: String,
    pub window_title: String,
    pub is_password_field: bool,
    pub control_name: String,
    pub automation_id: String,
    pub is_editable: bool,
    pub field_is_empty: Option<bool>,
    pub preceding_text: Option<String>,
    pub selected_text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppCategory {
    Terminal,
    Ide,
    Email,
    Chat,
    Document,
    Browser,
    PasswordManager,
    General,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensitivityVerdict {
    pub is_sensitive: bool,
    pub reasons: Vec<String>,
    pub category: AppCategory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EffectiveRoute {
    Local {
        forced_by_privacy: bool,
        reason: Option<String>,
    },
    Cloud {
        provider: CloudSttProvider,
    },
}

impl EffectiveRoute {
    pub fn label(&self) -> String {
        match self {
            Self::Local {
                forced_by_privacy: true,
                ..
            } => "Local (Privacy Lock)".to_string(),
            Self::Local {
                forced_by_privacy: false,
                ..
            } => "Local".to_string(),
            Self::Cloud { provider } => format!("Cloud ({})", provider.label()),
        }
    }
}

const BUILTIN_PASSWORD_MANAGERS: &[&str] = &[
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
];

const TERMINAL_PROCS: &[&str] = &[
    "wt",
    "windowsterminal",
    "powershell",
    "pwsh",
    "cmd",
    "alacritty",
    "wezterm-gui",
    "wezterm",
    "mintty",
    "conemu64",
    "conemu",
    "bash",
    "wsl",
    "hyper",
    "tabby",
];

const IDE_PROCS: &[&str] = &[
    "code",
    "cursor",
    "windsurf",
    "devenv",
    "idea64",
    "rustrover64",
    "pycharm64",
    "clion64",
    "goland64",
    "webstorm64",
    "rider64",
    "zed",
    "sublime_text",
    "neovide",
];

const EMAIL_PROCS: &[&str] = &["outlook", "thunderbird", "olk", "hxmail"];

const CHAT_PROCS: &[&str] = &[
    "slack",
    "discord",
    "teams",
    "ms-teams",
    "telegram",
    "whatsapp",
    "signal",
];

const DOCUMENT_PROCS: &[&str] = &["winword", "notepad", "notepad++", "obsidian", "notion"];

const BROWSER_PROCS: &[&str] = &[
    "chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc",
];

const INCOGNITO_MARKERS: &[&str] = &[
    "inprivate",
    "incognito",
    "private browsing",
    "private window",
    "tor browser",
];

fn normalize_process_stem(process_name: &str) -> String {
    let base = process_name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(process_name)
        .trim()
        .to_ascii_lowercase();
    base.strip_suffix(".exe").unwrap_or(&base).to_string()
}

fn process_matches(stem: &str, patterns: &[&str]) -> bool {
    if stem.is_empty() {
        return false;
    }
    patterns.iter().any(|&p| stem == p || stem.contains(p))
}

fn detect_category(process_name: &str) -> AppCategory {
    let stem = normalize_process_stem(process_name);
    if process_matches(&stem, BUILTIN_PASSWORD_MANAGERS) {
        AppCategory::PasswordManager
    } else if process_matches(&stem, TERMINAL_PROCS) {
        AppCategory::Terminal
    } else if process_matches(&stem, IDE_PROCS) {
        AppCategory::Ide
    } else if process_matches(&stem, EMAIL_PROCS) {
        AppCategory::Email
    } else if process_matches(&stem, CHAT_PROCS) {
        AppCategory::Chat
    } else if process_matches(&stem, DOCUMENT_PROCS) {
        AppCategory::Document
    } else if process_matches(&stem, BROWSER_PROCS) {
        AppCategory::Browser
    } else {
        AppCategory::General
    }
}

/// Matches a keyword against a haystack (`window_title`, `control_name`, or `automation_id`).
/// Short keywords (<= 4 chars, e.g. `ssh`, `otp`, `irs`, `tax`, `cvv`, `ssn`, `pgp`) require
/// word/camelCase/snake_case boundaries so ordinary words like "first" or "syntax" or "flash"
/// do not trigger false positives.
fn contains_keyword(haystack: &str, keyword: &str) -> bool {
    let kw = keyword.trim().to_ascii_lowercase();
    if kw.is_empty() || haystack.is_empty() {
        return false;
    }
    let hay_lower = haystack.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel_idx) = hay_lower[search_from..].find(&kw) {
        let start = search_from + rel_idx;
        let end = start + kw.len();

        let needs_boundary = kw.len() <= 4 || kw.contains(' ');
        if !needs_boundary {
            return true;
        }

        let prev_ok = if start == 0 {
            true
        } else {
            let prev_orig = haystack[..start].chars().next_back();
            let curr_orig = haystack[start..].chars().next();
            match (prev_orig, curr_orig) {
                (Some(p), Some(c)) => {
                    !p.is_ascii_alphanumeric() || (p.is_ascii_lowercase() && c.is_ascii_uppercase())
                }
                _ => true,
            }
        };

        let next_ok = if end == haystack.len() {
            true
        } else {
            let last_orig = haystack[..end].chars().next_back();
            let next_orig = haystack[end..].chars().next();
            match (last_orig, next_orig) {
                (Some(l), Some(n)) => {
                    !n.is_ascii_alphanumeric()
                        || (l.is_ascii_lowercase() && n.is_ascii_uppercase())
                        || n.is_ascii_uppercase()
                }
                _ => true,
            }
        };

        if prev_ok && next_ok {
            return true;
        }

        // Advance past at least one char boundary.
        let step = hay_lower[start..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        search_from = start + step;
    }
    false
}

pub fn classify_context(
    ctx: &ForegroundContext,
    cfg: &PrivacyGuardConfig,
) -> SensitivityVerdict {
    let category = detect_category(&ctx.process_name);
    let mut reasons = Vec::new();

    if cfg.auto_lock_password_fields && ctx.is_password_field {
        reasons.push("password field".to_string());
    }

    let proc_stem = normalize_process_stem(&ctx.process_name);
    if !proc_stem.is_empty() {
        for sensitive_proc in &cfg.sensitive_processes {
            let pat = normalize_process_stem(sensitive_proc);
            if !pat.is_empty() && (proc_stem == pat || proc_stem.contains(&pat)) {
                reasons.push(format!("sensitive process: {}", ctx.process_name));
                break;
            }
        }
    }

    if cfg.auto_lock_incognito && !ctx.window_title.is_empty() {
        let title_lower = ctx.window_title.to_ascii_lowercase();
        for marker in INCOGNITO_MARKERS {
            if title_lower.contains(marker) {
                reasons.push(format!("private window ({marker})"));
                break;
            }
        }
    }

    for kw in &cfg.sensitive_title_keywords {
        if contains_keyword(&ctx.window_title, kw)
            || contains_keyword(&ctx.control_name, kw)
            || contains_keyword(&ctx.automation_id, kw)
        {
            reasons.push(format!("sensitive keyword: {kw}"));
            break;
        }
    }

    if cfg.redact_secret_patterns {
        if let Some(ref selected) = ctx.selected_text {
            if let Some(kind) = contains_secret_pattern(selected) {
                reasons.push(format!("secret pattern in selection ({kind})"));
            }
        }
    }

    SensitivityVerdict {
        is_sensitive: !reasons.is_empty(),
        reasons,
        category,
    }
}

fn pem_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----").expect("valid PEM regex")
    })
}

fn aws_key_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bAKIA[0-9A-Z]{16}\b").expect("valid AWS regex"))
}

fn github_token_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b(?:(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9_]{20,}|github_pat_[A-Za-z0-9_]{22,})\b")
            .expect("valid GitHub token regex")
    })
}

fn openai_key_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:^|[^A-Za-z0-9_])sk-[A-Za-z0-9_-]{17,}(?:$|[^A-Za-z0-9_-])")
            .expect("valid OpenAI key regex")
    })
}

fn ssn_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b\d{3}-\d{2}-\d{4}\b").expect("valid SSN regex"))
}

fn is_valid_card_prefix_and_len(digits: &[u8]) -> bool {
    let len = digits.len();
    if !(13..=19).contains(&len) {
        return false;
    }
    if digits.iter().all(|&d| d == digits[0]) {
        return false;
    }
    let first = digits[0];
    let p2 = (digits[0] as u16) * 10 + digits[1] as u16;
    let p4 = (digits[0] as u16) * 1000
        + (digits[1] as u16) * 100
        + (digits[2] as u16) * 10
        + digits[3] as u16;
    let p3 = p4 / 10;

    // Visa
    if first == 4 && matches!(len, 13 | 16 | 19) {
        return true;
    }
    // Mastercard
    if len == 16 && ((51..=55).contains(&p2) || (2221..=2720).contains(&p4)) {
        return true;
    }
    // American Express
    if len == 15 && (p2 == 34 || p2 == 37) {
        return true;
    }
    // Discover
    if matches!(len, 16 | 19) && (p4 == 6011 || p2 == 65 || (644..=649).contains(&p3)) {
        return true;
    }
    // Diners Club
    if (14..=19).contains(&len) && ((300..=305).contains(&p3) || p2 == 36 || p2 == 38 || p2 == 39)
    {
        return true;
    }
    // JCB
    if (16..=19).contains(&len) && (3528..=3589).contains(&p4) {
        return true;
    }
    // UnionPay
    if (16..=19).contains(&len) && p2 == 62 {
        return true;
    }
    false
}

#[allow(clippy::manual_is_multiple_of)]
fn luhn_check(digits: &[u8]) -> bool {
    let mut sum: u32 = 0;
    let mut double = false;
    for &d in digits.iter().rev() {
        let mut v = d as u32;
        if double {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
        double = !double;
    }
    sum % 10 == 0
}

fn contains_luhn_card(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let prev_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
            let mut digits = Vec::with_capacity(20);
            digits.push(bytes[i] - b'0');
            i += 1;
            let mut end = i;

            while i < bytes.len() {
                if bytes[i].is_ascii_digit() {
                    digits.push(bytes[i] - b'0');
                    i += 1;
                    end = i;
                } else if (bytes[i] == b' ' || bytes[i] == b'-')
                    && i + 1 < bytes.len()
                    && bytes[i + 1].is_ascii_digit()
                {
                    i += 1;
                } else {
                    break;
                }
            }

            let next_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
            if prev_ok && next_ok && is_valid_card_prefix_and_len(&digits) && luhn_check(&digits) {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

pub fn contains_secret_pattern(text: &str) -> Option<&'static str> {
    if pem_regex().is_match(text) {
        return Some("private_key");
    }
    if aws_key_regex().is_match(text) {
        return Some("aws_access_key");
    }
    if github_token_regex().is_match(text) {
        return Some("github_token");
    }
    if openai_key_regex().is_match(text) {
        return Some("openai_api_key");
    }
    if ssn_regex().is_match(text) {
        return Some("ssn");
    }
    if contains_luhn_card(text) {
        return Some("payment_card");
    }
    None
}

pub fn resolve_route(
    mode: PrivacyMode,
    verdict: &SensitivityVerdict,
    cloud_has_key: bool,
    provider: CloudSttProvider,
) -> EffectiveRoute {
    match mode {
        PrivacyMode::LocalOnly => EffectiveRoute::Local {
            forced_by_privacy: false,
            reason: None,
        },
        PrivacyMode::HybridAuto | PrivacyMode::CloudFast => {
            if verdict.is_sensitive {
                EffectiveRoute::Local {
                    forced_by_privacy: true,
                    reason: verdict.reasons.first().cloned(),
                }
            } else if !cloud_has_key {
                EffectiveRoute::Local {
                    forced_by_privacy: false,
                    reason: Some("no cloud API key configured".to_string()),
                }
            } else {
                EffectiveRoute::Cloud { provider }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_category_detection_covers_all_categories() {
        let cfg = PrivacyGuardConfig::default();
        let cases = [
            ("wt.exe", AppCategory::Terminal),
            ("WindowsTerminal.exe", AppCategory::Terminal),
            ("powershell.exe", AppCategory::Terminal),
            ("pwsh.exe", AppCategory::Terminal),
            ("alacritty.exe", AppCategory::Terminal),
            ("wezterm-gui.exe", AppCategory::Terminal),
            ("Code.exe", AppCategory::Ide),
            ("cursor.exe", AppCategory::Ide),
            ("rustrover64.exe", AppCategory::Ide),
            ("zed.exe", AppCategory::Ide),
            ("OUTLOOK.EXE", AppCategory::Email),
            ("thunderbird.exe", AppCategory::Email),
            ("Slack.exe", AppCategory::Chat),
            ("Discord.exe", AppCategory::Chat),
            ("WINWORD.EXE", AppCategory::Document),
            ("Obsidian.exe", AppCategory::Document),
            ("chrome.exe", AppCategory::Browser),
            ("msedge.exe", AppCategory::Browser),
            ("1Password.exe", AppCategory::PasswordManager),
            ("KeePassXC.exe", AppCategory::PasswordManager),
            ("calc.exe", AppCategory::General),
        ];

        for (proc_name, expected) in cases {
            let ctx = ForegroundContext {
                process_name: proc_name.to_string(),
                ..Default::default()
            };
            let v = classify_context(&ctx, &cfg);
            assert_eq!(v.category, expected, "process={proc_name}");
        }
    }

    #[test]
    fn classify_context_locks_on_password_pm_incognito_and_keywords() {
        let cfg = PrivacyGuardConfig::default();

        // Password field
        let pw_ctx = ForegroundContext {
            process_name: "chrome.exe".into(),
            is_password_field: true,
            ..Default::default()
        };
        assert!(classify_context(&pw_ctx, &cfg).is_sensitive);

        // Password manager
        let pm_ctx = ForegroundContext {
            process_name: "Bitwarden.exe".into(),
            ..Default::default()
        };
        assert!(classify_context(&pm_ctx, &cfg).is_sensitive);

        // Incognito browser title
        let incog_ctx = ForegroundContext {
            process_name: "msedge.exe".into(),
            window_title: "New Tab - InPrivate - Microsoft Edge".into(),
            ..Default::default()
        };
        assert!(classify_context(&incog_ctx, &cfg).is_sensitive);

        // Sensitive keyword in automation_id (camelCase) and control_name
        let auto_ctx = ForegroundContext {
            process_name: "chrome.exe".into(),
            automation_id: "userOtpInput".into(),
            ..Default::default()
        };
        assert!(classify_context(&auto_ctx, &cfg).is_sensitive);

        let ctrl_ctx = ForegroundContext {
            process_name: "chrome.exe".into(),
            control_name: "Billing Credit Card".into(),
            ..Default::default()
        };
        assert!(classify_context(&ctrl_ctx, &cfg).is_sensitive);

        // Benign editor window with words containing short substrings ("first", "syntax", "flash")
        let safe_ctx = ForegroundContext {
            process_name: "Code.exe".into(),
            window_title: "first_syntax_flash.rs - flowkey - Visual Studio Code".into(),
            is_editable: true,
            ..Default::default()
        };
        let safe_verdict = classify_context(&safe_ctx, &cfg);
        assert!(!safe_verdict.is_sensitive, "reasons: {:?}", safe_verdict.reasons);
    }

    #[test]
    fn secret_pattern_detection_handles_keys_ssn_pem_and_luhn() {
        assert_eq!(
            contains_secret_pattern("use key sk-proj-abcdef1234567890abcd here"),
            Some("openai_api_key")
        );
        assert_eq!(
            contains_secret_pattern("ghp_1234567890abcdef1234567890abcdef1234"),
            Some("github_token")
        );
        assert_eq!(
            contains_secret_pattern("github_pat_11ABCDEFG0123456789_abcdefghijklmnop"),
            Some("github_token")
        );
        assert_eq!(
            contains_secret_pattern("AKIAIOSFODNN7EXAMPLE"),
            Some("aws_access_key")
        );
        assert_eq!(
            contains_secret_pattern("ssn is 123-45-6789."),
            Some("ssn")
        );
        assert_eq!(
            contains_secret_pattern("-----BEGIN RSA PRIVATE KEY-----\nMIIE..."),
            Some("private_key")
        );
        // Luhn-valid Visa with spaces/hyphens and Amex 15-digit
        assert_eq!(
            contains_secret_pattern("card 4111 1111 1111 1111"),
            Some("payment_card")
        );
        assert_eq!(
            contains_secret_pattern("card 4111-1111-1111-1111"),
            Some("payment_card")
        );
        assert_eq!(
            contains_secret_pattern("amex 378282246310005"),
            Some("payment_card")
        );

        // Non-secrets: invalid Luhn, timestamps, short strings, ordinary words
        assert_eq!(contains_secret_pattern("4111-1111-1111-1112"), None);
        assert_eq!(contains_secret_pattern("1735300000000"), None);
        assert_eq!(contains_secret_pattern("0000-0000-0000-0000"), None);
        assert_eq!(contains_secret_pattern("ask-me-anything-about-rust-today"), None);
        assert_eq!(contains_secret_pattern("sk-short"), None);
    }

    #[test]
    fn route_resolution_respects_air_gap_in_all_modes() {
        let safe = SensitivityVerdict {
            is_sensitive: false,
            reasons: vec![],
            category: AppCategory::Document,
        };
        let sensitive = SensitivityVerdict {
            is_sensitive: true,
            reasons: vec!["password field".to_string()],
            category: AppCategory::Browser,
        };

        let r1 = resolve_route(PrivacyMode::LocalOnly, &safe, true, CloudSttProvider::Groq);
        assert_eq!(r1.label(), "Local");

        let r2 = resolve_route(
            PrivacyMode::HybridAuto,
            &safe,
            true,
            CloudSttProvider::Groq,
        );
        assert_eq!(r2.label(), "Cloud (Groq)");

        let r3 = resolve_route(
            PrivacyMode::CloudFast,
            &sensitive,
            true,
            CloudSttProvider::OpenAi,
        );
        assert_eq!(r3.label(), "Local (Privacy Lock)");

        let r4 = resolve_route(
            PrivacyMode::HybridAuto,
            &safe,
            false,
            CloudSttProvider::Deepgram,
        );
        assert_eq!(
            r4,
            EffectiveRoute::Local {
                forced_by_privacy: false,
                reason: Some("no cloud API key configured".to_string()),
            }
        );
    }

    #[test]
    fn classify_context_respects_disabled_privacy_toggles() {
        let cfg = PrivacyGuardConfig {
            auto_lock_password_fields: false,
            auto_lock_incognito: false,
            redact_secret_patterns: false,
            ..Default::default()
        };

        let ctx = ForegroundContext {
            process_name: "chrome.exe".into(),
            window_title: "Incognito Tab".into(),
            is_password_field: true,
            selected_text: Some("AKIAIOSFODNN7EXAMPLE".into()),
            ..Default::default()
        };
        assert!(!classify_context(&ctx, &cfg).is_sensitive);
    }

    #[test]
    fn classify_context_checks_selected_text_for_secrets() {
        let cfg = PrivacyGuardConfig::default();
        let ctx = ForegroundContext {
            process_name: "notepad.exe".into(),
            window_title: "notes.txt".into(),
            selected_text: Some("token=ghp_1234567890abcdef1234567890abcdef1234".into()),
            ..Default::default()
        };
        let verdict = classify_context(&ctx, &cfg);
        assert!(verdict.is_sensitive);
        assert!(verdict.reasons[0].contains("github_token"));
    }

    #[test]
    fn classify_context_handles_full_paths_and_custom_processes() {
        let mut cfg = PrivacyGuardConfig::default();
        cfg.sensitive_processes.push("my_vault".to_string());

        let ctx = ForegroundContext {
            process_name: r"C:\Program Files\Custom\MY_VAULT.exe".into(),
            ..Default::default()
        };
        assert!(classify_context(&ctx, &cfg).is_sensitive);
    }

    #[test]
    fn secret_pattern_handles_mc_discover_and_hex_non_cards() {
        assert_eq!(
            contains_secret_pattern("mc 5500000000000004"),
            Some("payment_card")
        );
        assert_eq!(
            contains_secret_pattern("disc 6011111111111117"),
            Some("payment_card")
        );
        // Hex hash / non-card prefix should not trigger
        assert_eq!(contains_secret_pattern("sha 4111111111111111deadbeef"), None);
        assert_eq!(contains_secret_pattern("id 1234567890123456"), None);
    }

    #[test]
    fn effective_route_labels_for_all_cloud_providers() {
        assert_eq!(
            EffectiveRoute::Cloud {
                provider: CloudSttProvider::OpenAi
            }
            .label(),
            "Cloud (OpenAI)"
        );
        assert_eq!(
            EffectiveRoute::Cloud {
                provider: CloudSttProvider::Deepgram
            }
            .label(),
            "Cloud (Deepgram)"
        );
        assert_eq!(
            EffectiveRoute::Cloud {
                provider: CloudSttProvider::CustomOpenAiCompat
            }
            .label(),
            "Cloud (Custom)"
        );
    }
}
