#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use std::process::ExitCode;

use flowkey_core::config::{AppConfig, CloudSttProvider, KeyboardViewMode, PrivacyMode};
use flowkey_core::postprocess::{process_transcript, PostProcessInput, PostProcessOutput};
use flowkey_core::privacy::{
    classify_context, contains_secret_pattern, resolve_route, AppCategory, EffectiveRoute,
    ForegroundContext,
};
use flowkey_engine::sidecar::detect_cpu_capabilities;
use flowkey_input::debouncer::{HookDecision, KeyEventKind, StuckKeyDebouncer, VK_SPACE};
use flowkey_input::injector::{plan_injection, InjectionMethod};
use flowkey_input::keyboard::FloatingKeyboardModel;
use flowkey_win32::theme::{PillLayout, PillZone};

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

fn print_version() {
    println!(
        "flowkey {} ({}-{}) sse4.2-n5030-safe",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH,
        std::env::consts::OS
    );
}

fn print_cpu_check() {
    let caps = detect_cpu_capabilities();
    let payload = serde_json::json!({
        "capabilities": caps,
        "n5030_safe_baseline": "SSE4.2 max (no AVX/AVX2/FMA/F16C/BMI2 required)",
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
    );
}

fn print_default_config() {
    let cfg = AppConfig::default();
    println!(
        "{}",
        serde_json::to_string_pretty(&cfg).unwrap_or_else(|_| "{}".to_string())
    );
}

fn run_self_test() -> Result<(), String> {
    let cfg = AppConfig::default();

    // 1. Privacy context classification & air-gap routing
    let pwd_ctx = ForegroundContext {
        process_name: "notepad.exe".to_string(),
        window_title: "Sign In".to_string(),
        is_password_field: true,
        is_editable: true,
        ..Default::default()
    };
    let verdict = classify_context(&pwd_ctx, &cfg.privacy);
    if !verdict.is_sensitive {
        return Err("expected password field to be classified sensitive".to_string());
    }
    let route = resolve_route(
        PrivacyMode::CloudFast,
        &verdict,
        true,
        CloudSttProvider::Groq,
    );
    if !matches!(
        route,
        EffectiveRoute::Local {
            forced_by_privacy: true,
            ..
        }
    ) {
        return Err("expected CloudFast + sensitive context to force Local route".to_string());
    }

    // 2. Secret pattern detection
    if contains_secret_pattern("token is ghp_1234567890abcdef1234567890abcdef1234").is_none() {
        return Err("expected secret scanner to flag GitHub token".to_string());
    }

    // 3. Wispr Flow+ post-processing
    let doc_ctx = ForegroundContext {
        process_name: "WINWORD.EXE".to_string(),
        window_title: "Notes.docx".to_string(),
        is_editable: true,
        field_is_empty: Some(true),
        ..Default::default()
    };
    let doc_verdict = classify_context(&doc_ctx, &cfg.privacy);
    let pp = process_transcript(
        &PostProcessInput {
            raw_text: "um hello scratch that good morning",
            context: &doc_ctx,
            verdict: &doc_verdict,
            command_mode: false,
        },
        &cfg.dictation,
    );
    match pp {
        PostProcessOutput::InsertText(text) if text.contains("Good morning") => {}
        other => {
            return Err(format!("unexpected postprocess output: {other:?}"));
        }
    }

    // 4. Stuck-key debouncer
    let mut debouncer = StuckKeyDebouncer::new(cfg.input_rescue.clone());
    if debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1000) != HookDecision::Allow {
        return Err("first spacebar down should be allowed".to_string());
    }
    if debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyUp, false, 1020) != HookDecision::Allow {
        return Err("spacebar up should always be allowed".to_string());
    }
    if debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1030)
        != HookDecision::BlockChatter
    {
        return Err("chatter spacebar down within 10ms should be blocked".to_string());
    }

    // 5. Floating keyboard model
    let kb = FloatingKeyboardModel::new(KeyboardViewMode::CompactRescue);
    if kb.keys().is_empty() {
        return Err("CompactRescue keyboard should have keys".to_string());
    }

    // 6. Injection planner
    let term_ctx = ForegroundContext {
        process_name: "WindowsTerminal.exe".to_string(),
        window_title: "PowerShell".to_string(),
        is_editable: true,
        field_is_empty: Some(true),
        ..Default::default()
    };
    let plan = plan_injection("echo hi\n", &term_ctx, AppCategory::Terminal);
    if plan.final_text.ends_with('\n') {
        return Err("terminal injection plan must strip trailing newline".to_string());
    }
    if matches!(plan.method, InjectionMethod::ClipboardCtrlV) {
        return Err("WindowsTerminal should not use plain Ctrl+V".to_string());
    }

    // 7. Pill layout hit-testing
    let layout = PillLayout::new();
    let mic_rect = layout.zone_rect(PillZone::MicButton);
    if layout.hit_test(mic_rect.x + 5.0, mic_rect.y + 5.0) != Some(PillZone::MicButton) {
        return Err("PillLayout hit_test failed on MicButton".to_string());
    }

    Ok(())
}

fn print_usage() {
    println!("FlowKey — Hybrid Native Windows Dictation Suite");
    println!("Usage: flowkey [FLAG]");
    println!("  --version              Print version, target, and N5030 ISA tag");
    println!("  --check-cpu            Inspect CPU ISA capabilities as JSON");
    println!("  --dump-default-config  Print default configuration as JSON");
    println!("  --self-test            Run core privacy, postprocess, debouncer, and UI checks");
}

fn main() -> ExitCode {
    init_tracing();

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(flag) = args.first().map(String::as_str) {
        match flag {
            "--version" => {
                print_version();
                return ExitCode::SUCCESS;
            }
            "--check-cpu" => {
                print_cpu_check();
                return ExitCode::SUCCESS;
            }
            "--dump-default-config" => {
                print_default_config();
                return ExitCode::SUCCESS;
            }
            "--self-test" => match run_self_test() {
                Ok(()) => {
                    println!("SELF-TEST OK");
                    return ExitCode::SUCCESS;
                }
                Err(err) => {
                    eprintln!("SELF-TEST FAILED: {err}");
                    return ExitCode::FAILURE;
                }
            },
            "--help" | "-h" => {
                print_usage();
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("Unknown argument: {other}");
                print_usage();
                return ExitCode::FAILURE;
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };

        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }

        let _instance_guard =
            match flowkey_win32::platform::job::SingleInstanceGuard::acquire_default() {
                Ok(Some(guard)) => guard,
                Ok(None) => {
                    tracing::info!("Another FlowKey instance is already running; exiting.");
                    return ExitCode::SUCCESS;
                }
                Err(err) => {
                    tracing::error!("Mutex acquisition failed: {err}");
                    return ExitCode::FAILURE;
                }
            };

        let config_path = AppConfig::default_config_dir().join("config.toml");
        let config = if config_path.exists() {
            AppConfig::load_from_path(&config_path).unwrap_or_default()
        } else {
            AppConfig::default()
        };
        if let Err(err) = flowkey_win32::runtime::run_app(config, config_path) {
            tracing::error!("FlowKey runtime error: {err}");
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    }

    #[cfg(not(target_os = "windows"))]
    {
        print_usage();
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_test_passes() {
        run_self_test().expect("self-test should pass");
    }
}
