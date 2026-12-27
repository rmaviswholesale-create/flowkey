use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use flowkey_core::config::{AppConfig, CloudSttProvider, PrivacyMode};
use flowkey_core::history::{HistoryEntry, HistoryStore};
use flowkey_core::postprocess::{
    build_whisper_prompt, process_transcript, PostProcessInput, PostProcessOutput,
    SelectionTransform, VoiceCommand,
};
use flowkey_core::privacy::{
    classify_context, contains_secret_pattern, resolve_route, AppCategory, ForegroundContext,
};
use flowkey_core::secrets::{EnvFallbackSecretStore, SecretStore};
use flowkey_core::state::AppState;
use flowkey_engine::audio::{encode_wav_16k_mono, trim_silence_vad};
use flowkey_engine::models::{download_model, list_installed_models, N5030_MODELS};
use flowkey_engine::router::HybridEngine;
use flowkey_engine::sidecar::{SidecarConfig, SidecarManager};
use flowkey_input::debouncer::{DebouncerStats, StuckKeyDebouncer};
use flowkey_input::injector::{plan_injection, InjectionPlan};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_RETURN};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, KillTimer, PostMessageW, PostQuitMessage, SetTimer,
    TranslateMessage, MSG, SW_SHOWNORMAL, WM_TIMER,
};

use crate::platform::audio::WasapiRecorder;
use crate::platform::inject::{
    clipboard_set_text, execute_injection_plan, read_selection_via_clipboard, send_vk,
    send_vk_chord, undo_last,
};
use crate::platform::job::ChildJobObject;
use crate::platform::kb_hook::HookController;
use crate::platform::secrets::DpapiSecretStore;
use crate::platform::to_wide_null;
use crate::platform::uia::inspect_foreground_context;
use crate::ui::keyboard::FloatingKeyboardWindow;
use crate::ui::pill::{PillViewModel, PillWindow};
use crate::ui::settings::SettingsWindow;
use crate::ui::tray::{TrayIcon, TrayStatus};
use crate::ui::{UiEvent, WM_FLOWKEY_WAKE};

enum WorkerJob {
    Transcribe {
        samples_16k: Vec<f32>,
        context: ForegroundContext,
        command_mode: bool,
        config: Box<AppConfig>,
    },
    DownloadModel {
        model_id: String,
        models_dir: PathBuf,
    },
}

enum WorkerEvent {
    TranscriptionDone {
        result: Box<Result<ProcessedDictation, String>>,
    },
    ModelDownloadDone {
        model_id: String,
        result: Result<PathBuf, String>,
    },
}

struct ProcessedDictation {
    final_text: String,
    route_label: String,
    app_name: String,
    category: AppCategory,
    is_sensitive: bool,
    latency_ms: u64,
    duration_ms: u64,
    context: ForegroundContext,
    command: Option<VoiceCommand>,
    plan: Option<InjectionPlan>,
}

struct ActiveCapture {
    recorder: WasapiRecorder,
    context: ForegroundContext,
    started_at: Instant,
}

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn total_blocked(stats: &DebouncerStats) -> u64 {
    stats.blocked_space_chatter + stats.blocked_backspace_chatter + stats.blocked_stuck_repeats
}

fn build_sidecar_config(config: &AppConfig, config_dir: &Path) -> SidecarConfig {
    let models_dir = resolve_models_dir(config_dir, &config.local.models_dir);
    let model_path = models_dir.join(&config.local.active_model);
    let mut extra_args = Vec::new();
    if !config.local.language.trim().is_empty() {
        extra_args.push("-l".to_string());
        extra_args.push(config.local.language.clone());
    }
    SidecarConfig {
        executable_path: resolve_relative_to_exe(&config.local.sidecar_path),
        model_path,
        host: "127.0.0.1".to_string(),
        port: config.local.port,
        threads: config.local.threads,
        idle_unload_secs: config.local.idle_unload_secs,
        extra_args,
    }
}

pub fn run_app(mut config: AppConfig, config_path: PathBuf) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let config_dir = config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(AppConfig::default_config_dir);

    let dpapi = DpapiSecretStore::new(config_dir.join("secrets.json"))
        .map_err(|e| format!("Failed to initialize DPAPI secret store: {e}"))?;
    let secrets: Arc<dyn SecretStore> = Arc::new(EnvFallbackSecretStore::new(dpapi));

    let job = Arc::new(ChildJobObject::new()?);
    let models_dir = resolve_models_dir(&config_dir, &config.local.models_dir);
    let sidecar_cfg = build_sidecar_config(&config, &config_dir);

    let job_clone = Arc::clone(&job);
    let sidecar = SidecarManager::new(sidecar_cfg).with_on_spawn(Arc::new(move |pid| {
        if let Err(err) = job_clone.assign_pid(pid) {
            tracing::warn!("Failed to assign sidecar pid {pid} to Job Object: {err}");
        }
    }));

    let engine = Arc::new(HybridEngine::new(sidecar));

    let mut history = HistoryStore::open(
        config_dir.join("history.jsonl"),
        config.history.max_entries,
    );

    let debouncer = Arc::new(Mutex::new(StuckKeyDebouncer::new(
        config.input_rescue.clone(),
    )));

    let (ui_tx, ui_rx): (Sender<UiEvent>, Receiver<UiEvent>) = mpsc::channel();
    let (worker_ev_tx, worker_ev_rx): (Sender<WorkerEvent>, Receiver<WorkerEvent>) = mpsc::channel();
    let (worker_job_tx, worker_job_rx): (Sender<WorkerJob>, Receiver<WorkerJob>) = mpsc::channel();

    let initial_view = PillViewModel {
        app_state: AppState::Idle,
        privacy_mode: config.privacy_mode,
        sensitive_active: false,
        keyboard_visible: config.ui.keyboard_visible_on_start,
        command_mode: false,
        hold_to_talk_ms: config.ui.hold_to_talk_threshold_ms,
        anim_tick: 0,
    };

    let pill = PillWindow::create(
        ui_tx.clone(),
        config.ui.pill_x,
        config.ui.pill_y,
        initial_view,
    )?;
    let pill_hwnd = pill.hwnd();

    let keyboard = FloatingKeyboardWindow::create(
        ui_tx.clone(),
        pill_hwnd,
        config.ui.keyboard_mode,
        None,
        None,
        config.ui.keyboard_visible_on_start,
    )?;

    let initial_deb_stats = debouncer
        .lock()
        .map(|d| d.stats())
        .unwrap_or_default();

    let tray = TrayIcon::create(
        ui_tx.clone(),
        pill_hwnd,
        TrayStatus {
            is_recording: false,
            privacy_mode: config.privacy_mode,
            active_model: config.local.active_model.clone(),
            keyboard_visible: config.ui.keyboard_visible_on_start,
            debouncer_enabled: config.input_rescue.enabled,
            blocked_keys_total: total_blocked(&initial_deb_stats),
        },
    )?;

    let settings = SettingsWindow::create(ui_tx.clone(), pill_hwnd, config.clone())?;

    let mut hooks = HookController::start(
        Arc::clone(&debouncer),
        pill_hwnd,
        config.ui.hotkey_mouse_xbutton,
    )?;

    // Spawn dedicated STT / postprocess / model-download worker thread
    let worker_engine = Arc::clone(&engine);
    let worker_secrets = Arc::clone(&secrets);
    let wake_hwnd_val = pill_hwnd.0 as isize;
    let worker_handle = thread::Builder::new()
        .name("flowkey-worker".to_string())
        .spawn(move || {
            let wake_hwnd = HWND(wake_hwnd_val as *mut core::ffi::c_void);
            while let Ok(job) = worker_job_rx.recv() {
                match job {
                    WorkerJob::Transcribe {
                        samples_16k,
                        context,
                        command_mode,
                        config,
                    } => {
                        let result = process_audio_job(
                            &worker_engine,
                            worker_secrets.as_ref(),
                            samples_16k,
                            context,
                            command_mode,
                            &config,
                        );
                        let _ = worker_ev_tx.send(WorkerEvent::TranscriptionDone {
                            result: Box::new(result),
                        });
                        unsafe {
                            let _ = PostMessageW(
                                Some(wake_hwnd),
                                WM_FLOWKEY_WAKE,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                    WorkerJob::DownloadModel {
                        model_id,
                        models_dir,
                    } => {
                        let res = if let Some(entry) =
                            N5030_MODELS.iter().find(|m| m.filename == model_id)
                        {
                            download_model(entry, &models_dir, |_dl, _total| {})
                                .map_err(|e| e.to_string())
                        } else {
                            Err(format!("Unknown model: {model_id}"))
                        };
                        let _ = worker_ev_tx.send(WorkerEvent::ModelDownloadDone {
                            model_id,
                            result: res,
                        });
                        unsafe {
                            let _ = PostMessageW(
                                Some(wake_hwnd),
                                WM_FLOWKEY_WAKE,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }
            }
        })
        .map_err(|e| format!("Failed to spawn worker thread: {e}"))?;

    // 5-second maintenance timer for 75s whisper-server idle unload + tray stats refresh
    let idle_timer_id = unsafe { SetTimer(None, 0, 5_000, None) };

    let mut app_state = AppState::Idle;
    let mut command_mode = false;
    let mut sensitive_active = false;
    let mut active_capture: Option<ActiveCapture> = None;
    let mut last_injection: Option<(AppCategory, usize)> = None;

    let mut msg = MSG::default();
    loop {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }

        if msg.message == WM_TIMER && msg.hwnd.0.is_null() {
            engine.sidecar().check_idle_unload(Instant::now());
            let deb_stats = debouncer.lock().map(|d| d.stats()).unwrap_or_default();
            tray.update_status(TrayStatus {
                is_recording: matches!(app_state, AppState::Recording { .. }),
                privacy_mode: config.privacy_mode,
                active_model: config.local.active_model.clone(),
                keyboard_visible: keyboard.is_visible(),
                debouncer_enabled: config.input_rescue.enabled,
                blocked_keys_total: total_blocked(&deb_stats),
            });
            continue;
        }

        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Drain UI events
        while let Ok(ev) = ui_rx.try_recv() {
            match ev {
                UiEvent::StartDictation => {
                    if app_state != AppState::Idle {
                        continue;
                    }
                    let context = inspect_foreground_context();
                    let verdict = classify_context(&context, &config.privacy);
                    sensitive_active = verdict.is_sensitive;
                    engine.prewarm_local_if_needed(&config, secrets.as_ref(), &context);

                    match WasapiRecorder::start() {
                        Ok(rec) => {
                            pill.set_live_rms_handle(Some(rec.live_rms_handle()));
                            active_capture = Some(ActiveCapture {
                                recorder: rec,
                                context,
                                started_at: Instant::now(),
                            });
                            app_state = AppState::Recording {
                                started_at_ms: unix_ms_now(),
                                hold_mode: false,
                            };
                        }
                        Err(err) => {
                            tracing::error!("Failed to start audio capture: {err}");
                            app_state = AppState::Idle;
                        }
                    }
                }
                UiEvent::StopDictation => {
                    if !matches!(app_state, AppState::Recording { .. }) {
                        continue;
                    }
                    pill.set_live_rms_handle(None);
                    if let Some(cap) = active_capture.take() {
                        let samples_16k = cap.recorder.stop();
                        let verdict = classify_context(&cap.context, &config.privacy);
                        let has_key = has_configured_cloud_key(&secrets, config.cloud.provider);
                        let route = resolve_route(
                            config.privacy_mode,
                            &verdict,
                            has_key,
                            config.cloud.provider,
                        );
                        let _ = cap.started_at;
                        app_state = AppState::Transcribing { route };
                        let _ = worker_job_tx.send(WorkerJob::Transcribe {
                            samples_16k,
                            context: cap.context,
                            command_mode,
                            config: Box::new(config.clone()),
                        });
                    } else {
                        app_state = AppState::Idle;
                    }
                }
                UiEvent::ToggleDictation => {
                    if app_state == AppState::Idle {
                        let _ = ui_tx.send(UiEvent::StartDictation);
                        unsafe {
                            let _ = PostMessageW(Some(pill_hwnd), WM_FLOWKEY_WAKE, WPARAM(0), LPARAM(0));
                        }
                    } else if matches!(app_state, AppState::Recording { .. }) {
                        let _ = ui_tx.send(UiEvent::StopDictation);
                        unsafe {
                            let _ = PostMessageW(Some(pill_hwnd), WM_FLOWKEY_WAKE, WPARAM(0), LPARAM(0));
                        }
                    }
                }
                UiEvent::CyclePrivacyMode => {
                    config.privacy_mode = match config.privacy_mode {
                        PrivacyMode::LocalOnly => PrivacyMode::HybridAuto,
                        PrivacyMode::HybridAuto => PrivacyMode::CloudFast,
                        PrivacyMode::CloudFast => PrivacyMode::LocalOnly,
                    };
                }
                UiEvent::SetPrivacyMode(mode) => {
                    config.privacy_mode = mode;
                }
                UiEvent::ToggleKeyboard => {
                    let next = !keyboard.is_visible();
                    keyboard.set_visible(next);
                    config.ui.keyboard_visible_on_start = next;
                }
                UiEvent::SetKeyboardMode(mode) => {
                    keyboard.set_mode(mode);
                    config.ui.keyboard_mode = mode;
                }
                UiEvent::ToggleCommandMode => {
                    command_mode = !command_mode;
                }
                UiEvent::OpenQuickMenu { screen_x, screen_y } => {
                    tray.show_popup_menu(screen_x, screen_y);
                }
                UiEvent::ToggleDebouncer => {
                    config.input_rescue.enabled = !config.input_rescue.enabled;
                    if let Ok(mut d) = debouncer.lock() {
                        d.update_config(config.input_rescue.clone());
                    }
                }
                UiEvent::UndoLastDictation => {
                    if let Some((cat, utf16_len)) = last_injection.take() {
                        if let Err(err) = undo_last(cat, utf16_len) {
                            tracing::warn!("Undo last dictation failed: {err}");
                        }
                    }
                }
                UiEvent::OpenSettings => {
                    let deb_stats = debouncer.lock().map(|d| d.stats()).unwrap_or_default();
                    let recent = history.recent(1);
                    let latest = recent.first().map(|e| e.text.as_str()).unwrap_or("");
                    let installed = list_installed_models(&models_dir);
                    let status = if installed.iter().any(|p| {
                        p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n == config.local.active_model)
                    }) {
                        format!("Model installed: {}", config.local.active_model)
                    } else {
                        format!("Model missing: {} (click Download)", config.local.active_model)
                    };
                    settings.open(&config, &deb_stats, latest, &status);
                }
                UiEvent::OpenConfigFolder => {
                    let _ = std::fs::create_dir_all(&config_dir);
                    let dir_w = to_wide_null(&config_dir.to_string_lossy());
                    let open_w = to_wide_null("open");
                    unsafe {
                        ShellExecuteW(
                            None,
                            PCWSTR(open_w.as_ptr()),
                            PCWSTR(dir_w.as_ptr()),
                            PCWSTR::null(),
                            PCWSTR::null(),
                            SW_SHOWNORMAL,
                        );
                    }
                }
                UiEvent::PillMoved { x, y } => {
                    config.ui.pill_x = Some(x);
                    config.ui.pill_y = Some(y);
                }
                UiEvent::KeyboardMoved { .. } | UiEvent::KeyboardKeyAction(_) => {}
                UiEvent::SettingsSaved(new_cfg) => {
                    config = *new_cfg;
                    engine
                        .sidecar()
                        .update_config(build_sidecar_config(&config, &config_dir));
                    if let Ok(mut d) = debouncer.lock() {
                        d.update_config(config.input_rescue.clone());
                    }
                    hooks.set_hotkey_xbutton(config.ui.hotkey_mouse_xbutton);
                    let _ = config.save_atomic(&config_path);
                }
                UiEvent::SaveApiKey { provider, key } => {
                    let secret_key = provider.secret_key_name();
                    if let Err(err) = secrets.set(secret_key, &key) {
                        tracing::error!("Failed to save API key to DPAPI vault: {err}");
                    }
                }
                UiEvent::DownloadModel { model_id } => {
                    let _ = worker_job_tx.send(WorkerJob::DownloadModel {
                        model_id,
                        models_dir: models_dir.clone(),
                    });
                }
                UiEvent::ClearHistory => {
                    if let Err(err) = history.clear() {
                        tracing::warn!("Failed to clear history: {err}");
                    }
                }
                UiEvent::CopyHistoryEntry(text) => {
                    if let Err(err) = clipboard_set_text(&text) {
                        tracing::warn!("Failed to copy history text: {err}");
                    }
                }
                UiEvent::ExitApp => {
                    unsafe {
                        PostQuitMessage(0);
                    }
                }
            }
        }

        // Drain worker events
        while let Ok(wev) = worker_ev_rx.try_recv() {
            match wev {
                WorkerEvent::TranscriptionDone { result } => {
                    app_state = AppState::Idle;
                    sensitive_active = false;
                    match *result {
                        Ok(done) => {
                            if let Some(cmd) = done.command {
                                command_mode = false;
                                handle_voice_command(
                                    cmd,
                                    &engine,
                                    &config,
                                    secrets.as_ref(),
                                    &done.context,
                                    done.is_sensitive,
                                    &mut last_injection,
                                );
                            } else if let Some(plan) = done.plan {
                                if !plan.final_text.is_empty() {
                                    if let Err(err) = execute_injection_plan(&plan) {
                                        tracing::error!("Injection failed: {err}");
                                    } else {
                                        last_injection =
                                            Some((done.category, plan.char_len_utf16));
                                        let has_secret =
                                            contains_secret_pattern(&plan.final_text).is_some();
                                        let skip_hist = (done.is_sensitive
                                            && config.privacy.skip_history_when_sensitive)
                                            || has_secret;
                                        if config.history.enabled && !skip_hist {
                                            let entry = HistoryEntry {
                                                id: 0,
                                                timestamp_unix_ms: unix_ms_now(),
                                                text: done.final_text.clone(),
                                                route_label: done.route_label,
                                                app_name: done.app_name,
                                                duration_ms: done.duration_ms,
                                                latency_ms: done.latency_ms,
                                                word_count: done
                                                    .final_text
                                                    .split_whitespace()
                                                    .count(),
                                            };
                                            let _ = history.append(entry);
                                            settings.update_latest_history(&done.final_text);
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            tracing::error!("Transcription pipeline error: {err}");
                        }
                    }
                }
                WorkerEvent::ModelDownloadDone { model_id, result } => match result {
                    Ok(path) => {
                        settings.set_model_status(&format!(
                            "Downloaded {} ({})",
                            model_id,
                            path.display()
                        ));
                    }
                    Err(err) => {
                        settings.set_model_status(&format!("Download failed: {err}"));
                    }
                },
            }
        }

        // Sync UI surfaces
        let deb_stats = debouncer.lock().map(|d| d.stats()).unwrap_or_default();
        pill.update_state(PillViewModel {
            app_state: app_state.clone(),
            privacy_mode: config.privacy_mode,
            sensitive_active,
            keyboard_visible: keyboard.is_visible(),
            command_mode,
            hold_to_talk_ms: config.ui.hold_to_talk_threshold_ms,
            anim_tick: 0,
        });
        tray.update_status(TrayStatus {
            is_recording: matches!(app_state, AppState::Recording { .. }),
            privacy_mode: config.privacy_mode,
            active_model: config.local.active_model.clone(),
            keyboard_visible: keyboard.is_visible(),
            debouncer_enabled: config.input_rescue.enabled,
            blocked_keys_total: total_blocked(&deb_stats),
        });
        settings.update_debouncer_stats(&deb_stats);
    }

    // Clean shutdown
    if idle_timer_id != 0 {
        unsafe {
            let _ = KillTimer(None, idle_timer_id);
        }
    }
    hooks.stop();
    drop(active_capture.take());
    drop(worker_job_tx);
    let _ = worker_handle.join();
    engine.sidecar().shutdown();

    let (px, py) = pill.position();
    config.ui.pill_x = Some(px);
    config.ui.pill_y = Some(py);
    config.ui.keyboard_visible_on_start = keyboard.is_visible();
    if let Err(err) = config.save_atomic(&config_path) {
        tracing::warn!("Failed to save config on exit: {err}");
    }

    unsafe {
        CoUninitialize();
    }
    Ok(())
}

fn process_audio_job(
    engine: &HybridEngine,
    secrets: &dyn SecretStore,
    samples_16k: Vec<f32>,
    context: ForegroundContext,
    command_mode: bool,
    config: &AppConfig,
) -> Result<ProcessedDictation, String> {
    let trimmed = if config.local.vad_enabled {
        trim_silence_vad(&samples_16k, 0.012, 160)
    } else {
        samples_16k
    };

    if trimmed.len() < 1600 {
        return Ok(ProcessedDictation {
            final_text: String::new(),
            route_label: String::new(),
            app_name: context.process_name.clone(),
            category: AppCategory::General,
            is_sensitive: false,
            latency_ms: 0,
            duration_ms: 0,
            context,
            command: None,
            plan: None,
        });
    }

    let duration_ms = (trimmed.len() as u64 * 1000) / 16_000;
    let wav_bytes = encode_wav_16k_mono(&trimmed).map_err(|e| e.to_string())?;
    let prompt = build_whisper_prompt(&config.dictation.dictionary, 220);

    let (stt, verdict, route) = engine
        .transcribe(&wav_bytes, config, secrets, &context, &prompt)
        .map_err(|e| e.to_string())?;

    let category = verdict.category;
    let pp = process_transcript(
        &PostProcessInput {
            raw_text: &stt.text,
            context: &context,
            verdict: &verdict,
            command_mode,
        },
        &config.dictation,
    );

    match pp {
        PostProcessOutput::Empty => Ok(ProcessedDictation {
            final_text: String::new(),
            route_label: route.label(),
            app_name: context.process_name.clone(),
            category,
            is_sensitive: verdict.is_sensitive,
            latency_ms: stt.latency_ms,
            duration_ms,
            context,
            command: None,
            plan: None,
        }),
        PostProcessOutput::ExecuteCommand(cmd) => Ok(ProcessedDictation {
            final_text: String::new(),
            route_label: route.label(),
            app_name: context.process_name.clone(),
            category,
            is_sensitive: verdict.is_sensitive,
            latency_ms: stt.latency_ms,
            duration_ms,
            context,
            command: Some(cmd),
            plan: None,
        }),
        PostProcessOutput::InsertText(text) => {
            let plan = if text.is_empty() {
                None
            } else {
                Some(plan_injection(&text, &context, category))
            };
            Ok(ProcessedDictation {
                final_text: text,
                route_label: route.label(),
                app_name: context.process_name.clone(),
                category,
                is_sensitive: verdict.is_sensitive,
                latency_ms: stt.latency_ms,
                duration_ms,
                context,
                command: None,
                plan,
            })
        }
    }
}

fn handle_voice_command(
    cmd: VoiceCommand,
    engine: &HybridEngine,
    config: &AppConfig,
    secrets: &dyn SecretStore,
    context: &ForegroundContext,
    is_sensitive: bool,
    last_injection: &mut Option<(AppCategory, usize)>,
) {
    match cmd {
        VoiceCommand::DeleteLastDictation | VoiceCommand::Undo => {
            if let Some((cat, len)) = last_injection.take() {
                let _ = undo_last(cat, len);
            } else {
                let _ = send_vk_chord(&[VK_CONTROL.0], b'Z' as u16);
            }
        }
        VoiceCommand::SelectAll => {
            let _ = send_vk_chord(&[VK_CONTROL.0], b'A' as u16);
        }
        VoiceCommand::Copy => {
            let _ = send_vk_chord(&[VK_CONTROL.0], b'C' as u16);
        }
        VoiceCommand::Paste => {
            let _ = send_vk_chord(&[VK_CONTROL.0], b'V' as u16);
        }
        VoiceCommand::NewLine => {
            let _ = send_vk(VK_RETURN.0);
        }
        VoiceCommand::TransformSelection(transform) => {
            if let Some(sel) = read_selection_via_clipboard() {
                let transformed = match transform {
                    SelectionTransform::Uppercase => sel.to_uppercase(),
                    SelectionTransform::Lowercase => sel.to_lowercase(),
                    SelectionTransform::TitleCase => title_case(&sel),
                    SelectionTransform::BulletList => sel
                        .lines()
                        .map(|l| format!("- {}", l.trim()))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    SelectionTransform::NumberedList => sel
                        .lines()
                        .enumerate()
                        .map(|(i, l)| format!("{}. {}", i + 1, l.trim()))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    SelectionTransform::WrapQuotes => format!("\"{sel}\""),
                    SelectionTransform::WrapBackticks => format!("`{sel}`"),
                    SelectionTransform::TrimWhitespace => sel.trim().to_string(),
                    SelectionTransform::DeleteSelection => String::new(),
                    SelectionTransform::CloudRewrite { instruction } => {
                        if is_sensitive {
                            return;
                        }
                        match engine.polish_selection(&sel, &instruction, config, secrets, context) {
                            Ok(rewritten) => rewritten,
                            Err(err) => {
                                tracing::warn!("Cloud rewrite skipped: {err}");
                                return;
                            }
                        }
                    }
                };
                let ctx = inspect_foreground_context();
                let verdict = classify_context(&ctx, &config.privacy);
                let plan = plan_injection(&transformed, &ctx, verdict.category);
                let _ = execute_injection_plan(&plan);
            }
        }
    }
}

fn title_case(input: &str) -> String {
    input
        .split_whitespace()
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => {
                    format!("{}{}", first.to_uppercase(), chars.as_str().to_lowercase())
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_configured_cloud_key(secrets: &Arc<dyn SecretStore>, provider: CloudSttProvider) -> bool {
    secrets
        .get(provider.secret_key_name())
        .ok()
        .flatten()
        .is_some_and(|v| !v.trim().is_empty())
}

fn resolve_relative_to_exe(rel: &str) -> PathBuf {
    let p = PathBuf::from(rel);
    if p.is_absolute() {
        return p;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(&p);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    p
}

fn resolve_models_dir(config_dir: &Path, configured: &str) -> PathBuf {
    let p = PathBuf::from(configured);
    if p.is_absolute() {
        p
    } else {
        config_dir.join(p)
    }
}
