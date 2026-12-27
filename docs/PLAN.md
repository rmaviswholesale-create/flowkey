# FlowKey Implementation Plan

See [SPEC.md](SPEC.md) for the authoritative technical specification.

## Architecture & Frozen Crate Contracts

1. **`flowkey-core`** — pure domain logic (zero platform deps):
   - `config.rs`: `PrivacyMode`, `CloudSttProvider`, `FillerLevel`, `KeyboardViewMode`, `AppConfig`, `LocalEngineConfig`, `CloudConfig`, `PrivacyGuardConfig`, `DictationConfig`, `DictionaryEntry`, `SnippetEntry`, `AppStyleRule`, `KeyRescueConfig`, `UiConfig`, `HistoryConfig`
   - `secrets.rs`: `SecretStore`, `SecretError`, `MemorySecretStore`, `EnvFallbackSecretStore`
   - `privacy.rs`: `ForegroundContext`, `AppCategory`, `SensitivityVerdict`, `EffectiveRoute`, `classify_context`, `contains_secret_pattern`, `resolve_route`
   - `postprocess.rs`: `PostProcessInput`, `PostProcessOutput`, `VoiceCommand`, `SelectionTransform`, `process_transcript`, `build_whisper_prompt`
   - `state.rs`: `AppState`, `SessionStats`, `PillStateSnapshot`
   - `history.rs`: `HistoryEntry`, `HistoryStore` (atomic JSONL)

2. **`flowkey-engine`** — audio, local sidecar, cloud STT/LLM, hybrid air-gap router, models:
   - `error.rs`: `EngineError`
   - `audio.rs`: `TARGET_SAMPLE_RATE`, `interleaved_to_mono`, `resample_mono_linear`, `trim_silence_vad`, `compute_rms_level`, `encode_wav_16k_mono`
   - `multipart.rs`: `MultipartBuilder`
   - `sidecar.rs`: `CpuCapabilities`, `detect_cpu_capabilities`, `SidecarConfig`, `SidecarManager`
   - `cloud.rs`: `SttResult`, `transcribe_cloud`, `polish_with_cloud_llm`
   - `router.rs`: `HybridEngine`
   - `models.rs`: `ModelEntry`, `N5030_MODELS`, `list_installed_models`, `download_model`

3. **`flowkey-input`** — hardware key rescue, virtual keyboard layout, safe injection planner:
   - `debouncer.rs`: `VK_BACK`, `VK_SPACE`, `KeyEventKind`, `HookDecision`, `DebouncerStats`, `StuckKeyDebouncer`
   - `keyboard.rs`: `KeyAction`, `KeyAccent`, `KeyCap`, `FloatingKeyboardModel`
   - `injector.rs`: `InjectionMethod`, `InjectionPlan`, `plan_injection`

4. **`flowkey-win32`** — shared theme/pill geometry + Windows-only Win32/Direct2D/UIA/WASAPI/DPAPI/hooks/tray/settings/runtime.

5. **`flowkey-app`** — binary entrypoint with cross-platform CLI diagnostics (`--version`, `--check-cpu`, `--dump-default-config`, `--self-test`) and Windows Direct2D launch path.

## Parallel Workstreams (Disjoint File Ownership)
- Stream A: `crates/flowkey-core/**`
- Stream B: `crates/flowkey-engine/**`
- Stream C: `crates/flowkey-input/**`
- Stream D: `crates/flowkey-win32/**` + `crates/flowkey-app/**`
- Stream E: `scripts/**`, `.github/workflows/**`, `README.md` + build/audit `whisper-server.exe`

## Verification Gates
1. `cargo test --workspace` (all tests pass, 0 failures)
2. `cargo run -p flowkey-app -- --version / --check-cpu / --self-test`
3. `cargo clippy --workspace --all-targets -- -D warnings`
4. `cargo build --release --target x86_64-pc-windows-gnu -p flowkey-app`
5. `bash scripts/audit-n5030-binary.sh target/x86_64-pc-windows-gnu/release/flowkey.exe`
6. `bash scripts/audit-n5030-binary.sh dist/bin/whisper-server.exe`
7. `bash scripts/package-portable.sh`
