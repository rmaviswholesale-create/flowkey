# FlowKey — Hybrid Native Windows Dictation Suite Specification

**Target Hardware:** Lenovo IdeaPad 1 14IGL7 (`LENOVO_MT_82V6_BU_idea_FM_IdeaPad 1 14IGL7`, BIOS `KKCN10WW`, `RICOS-LAPTOP-HO`)
**License:** Dual-licensed MIT OR Apache-2.0
**Stack:** Custom Rust + `windows-rs` (`0.62`) + Direct2D / DirectWrite + C++17 `whisper.cpp` (`v1.9.6`) sidecar
**Version:** `0.1.0`

---

## 1. Hardware Profile & Resource Constraints

From the attached Windows System Information snapshot for `RICOS-LAPTOP-HO`:

| Property | Value | Engineering Implication |
|---|---|---|
| Manufacturer / Model | LENOVO `82V6` (`IdeaPad 1 14IGL7`) | Entry-level ultraportable Windows laptop |
| System Type | `x64-based PC` (Windows 10/11 64-bit) | Compile PE32+ `x86_64` binaries |
| CPU | Intel Pentium Silver N5030 @ 1.10 GHz (4 cores, 4 threads, burst ~3.1 GHz, 6 W TDP) | Thermal/power constrained; cap Whisper threads at `3` so UI & OS stay responsive |
| Microarchitecture / ISA | Gemini Lake Refresh (Goldmont Plus) — **SSE4.2 MAX** | **NO AVX, NO AVX2, NO FMA, NO F16C, NO BMI2, NO AVX-512.** Any stock prebuilt Whisper binary causes `STATUS_ILLEGAL_INSTRUCTION (0xC000001D)`! |
| RAM & Storage | Constrained budget RAM (typically 4–8 GB shared w/ UHD 605) & eMMC/entry SSD | **ZERO Electron, ZERO WebView2, ZERO Python/Node.** Unload local model process completely after 75 s idle! |
| Known Physical Issue | Spacebar & Backspace chatter / stick / over-press | Hardware rescue: `WH_KEYBOARD_LL` debouncer + toggleable mouse-clickable Direct2D Floating Keyboard |

### Memory Budget Targets

| Component | Idle RAM | Active Dictation RAM | Idle CPU |
|---|---|---|---|
| `flowkey.exe` (Rust + Win32 + Direct2D pill + hook + tray) | ~10–18 MB | ~14–26 MB | 0.0% (timer killed when idle) |
| Floating Keyboard (when toggled visible) | ~4–8 MB | ~4–8 MB | 0.0% |
| `whisper-server.exe` (`ggml-base.en-q5_1.bin`, ~60 MB file) | **0 MB** (unloaded after 75 s) | ~160–240 MB | 0.0% |
| `whisper-server.exe` (`ggml-tiny.en-q5_1.bin`, ~32 MB file) | **0 MB** (unloaded after 75 s) | ~100–150 MB | 0.0% |
| `whisper-server.exe` (`ggml-small.en-q5_1.bin`, ~190 MB file) | **0 MB** (unloaded after 75 s) | ~380–520 MB | 0.0% |
| **Total Idle (Pill + Hook + Tray)** | **~10–32 MB** | — | **0.0%** |

---

## 2. System Architecture

```mermaid
flowchart TD
    subgraph UI["Native Win32 + Direct2D Layer (flowkey-win32)"]
        PILL["Floating Pill\nWS_EX_NOACTIVATE\n30fps only while active"]
        KB["Floating Keyboard\nCompact Rescue / Full QWERTY / Symbols"]
        TRAY["System Tray + Settings Dialog\n(Pure Win32 Controls — No WebView2)"]
    end

    subgraph HOOKS["Input & Context Layer"]
        KBH["WH_KEYBOARD_LL + WH_MOUSE_LL\nLLKHF_INJECTED bypass"]
        DEB["StuckKeyDebouncer\nSpace & Backspace Rescue"]
        UIA["UIA Inspector + Window Info\nPassword / Empty-field / Caret Context"]
        WASAPI["WASAPI Audio Capture (cpal 0.18)\n16kHz Mono Resample + VAD Trim"]
    end

    subgraph CORE["Pure Core Logic (flowkey-core)"]
        CFG["AppConfig (TOML) + DPAPI Secrets"]
        PRIV["Privacy Guard & Classifier\nHard Air-Gap Router"]
        PP["Wispr Flow+ Post-Processor\nFillers / Backtrack / Lists / Snippets / Tone"]
        HIST["Atomic JSONL History\nSkipped When Sensitive"]
    end

    subgraph ENGINE["Hybrid STT Engine (flowkey-engine)"]
        ROUTER["HybridEngine Router"]
        SIDECAR["whisper-server.exe (127.0.0.1)\nv1.9.6 SSE4.2 static\n75s Idle Process Unload + Job Object"]
        CLOUD["Cloud BYOK Providers\nGroq / OpenAI / Deepgram / Custom\nSChannel native-tls"]
    end

    subgraph INJECT["Safe Injection (flowkey-input + platform/inject)"]
        PLAN["InjectionPlan\nUIA Smart Spacing + Terminal Guard"]
        SEND["SendInput Unicode / Clipboard Restore"]
    end

    KBH --> DEB
    PILL --> WASAPI
    PILL --> UIA
    KB --> SEND
    WASAPI --> ROUTER
    UIA --> PRIV
    PRIV --> ROUTER
    ROUTER -->|LocalOnly OR Sensitive| SIDECAR
    ROUTER -->|CloudFast OR HybridAuto safe| CLOUD
    CLOUD -.->|Network/5xx fallback| SIDECAR
    ROUTER --> PP
    PP --> PLAN
    PLAN --> SEND
    PP --> HIST
```

### Crate Breakdown

| Crate | Purpose | Dependencies |
|---|---|---|
| `flowkey-core` | Pure config, secret trait, privacy air-gap classifier, secret regex/Luhn scanner, Wispr Flow+ post-processing pipeline, state snapshots, atomic JSONL history | `serde`, `serde_json`, `toml`, `regex`, `thiserror`, `tracing` |
| `flowkey-engine` | Audio mixdown/resample/VAD/WAV encoding, RFC 7578 multipart builder, `whisper-server.exe` lifecycle + 75 s unload, Groq/OpenAI/Deepgram/Custom cloud STT & LLM polish, hybrid air-gap router, model catalog/downloader | `flowkey-core`, `ureq`, `hound`, `serde`, `serde_json`, `sha2`, `hex`, `thiserror`, `tracing` |
| `flowkey-input` | `StuckKeyDebouncer`, `FloatingKeyboardModel` (Compact Rescue / Full QWERTY / Symbols), `plan_injection` (UIA empty-field + Terminal/IDE protection) | `flowkey-core`, `serde`, `thiserror`, `tracing` |
| `flowkey-win32` | Shared Direct2D theme/pill layout + Windows-only Job Object, DPAPI vault, window/UIA inspection, SendInput/clipboard, `WH_KEYBOARD_LL`/`WH_MOUSE_LL`, WASAPI capture, Direct2D pill, Direct2D keyboard, tray icon, pure Win32 settings dialog, runtime loop | `flowkey-core`, `flowkey-engine`, `flowkey-input`; Windows-only: `windows 0.62`, `cpal 0.18` |
| `flowkey-app` | Thin native executable (`windows_subsystem = "windows"` in release), DPI awareness, single-instance mutex, CLI diagnostics (`--version`, `--check-cpu`, `--dump-default-config`, `--self-test`) | All 4 crates + `tracing-subscriber` |

---

## 3. Hybrid Online / Offline Privacy & Hard Air-Gap Guarantees

### Three Privacy Modes (1-Click Cycle on Floating Pill)

| Mode | Pill Badge & Color | Routing Behavior |
|---|---|---|
| `LocalOnly` | Green Shield (`LOCAL`) | **Zero network calls ever.** Routes exclusively to `127.0.0.1` `whisper-server.exe`. Disables cloud LLM polish. |
| `HybridAuto` *(default)* | Teal Auto (`HYBRID`) | Uses fast Cloud STT when the active app/field is safe AND a cloud key exists; **automatically locks to Local** on any sensitive signal. Falls back to Local if offline or cloud returns error. |
| `CloudFast` | Blue Cloud (`CLOUD`) | Uses Cloud STT for maximum speed on low-power N5030; **Sensitive Context Guard still forces Local** on password fields, password managers, incognito, banking/secret titles, or detected secret patterns. |

### Sensitive Context Classifier (`classify_context`)

Automatically marks a capture as `is_sensitive = true` (forcing `EffectiveRoute::Local { forced_by_privacy: true, .. }`) when ANY of these trigger:
1. `ctx.is_password_field == true` (from UIA `CurrentIsPassword`).
2. `process_name` matches built-in or user-configured sensitive processes: `1password`, `bitwarden`, `keepass`, `keepassxc`, `dashlane`, `lastpass`, `nordpass`, `enpass`, `protonpass`, `roboform`, `keypass`.
3. `window_title` contains incognito/private markers (when `auto_lock_incognito` is enabled): `inprivate`, `incognito`, `private browsing`, `private window`, `tor browser`.
4. `window_title`, `control_name`, or `automation_id` contains sensitive keywords: `password`, `passphrase`, `secret`, `api key`, `token`, `credential`, `ssh`, `pgp`, `seed phrase`, `recovery phrase`, `ssn`, `social security`, `credit card`, `debit card`, `cvv`, `bank`, `chase`, `wells fargo`, `bank of america`, `citibank`, `capital one`, `paypal`, `venmo`, `stripe`, `tax`, `irs`, `medical`, `health portal`, `mychart`, `sign in`, `log in`, `2fa`, `authenticator`, `otp`.
5. **Secret Pattern Scanner (`contains_secret_pattern`)** on selected text (before Cloud LLM rewrite) and transcripts (before history save):
   - OpenAI-style keys (`sk-...`)
   - GitHub tokens (`ghp_...`, `github_pat_...`)
   - AWS Access Key IDs (`AKIA...`)
   - US SSN (`\b\d{3}-\d{2}-\d{4}\b`)
   - Luhn-valid 13–19 digit payment card numbers
   - PEM private keys (`-----BEGIN ... PRIVATE KEY-----`)

### Hard Enforcement & Local Hygiene
- `HybridEngine::transcribe` refuses to invoke `cloud.rs` unless `EffectiveRoute::Cloud` is resolved.
- `HybridEngine::polish_selection` returns `EngineError::PrivacyBlocked` whenever `PrivacyMode::LocalOnly`, `verdict.is_sensitive`, or `contains_secret_pattern(text).is_some()`.
- Sensitive captures are **never written** to `history.jsonl` (when `skip_history_when_sensitive = true`).
- Audio stays strictly in RAM (`Vec<f32>` -> in-memory WAV bytes) and is dropped immediately after transcription. Zero `.wav` files written to disk!
- Cloud API keys are encrypted per-user with Windows DPAPI (`CryptProtectData` with `CRYPTPROTECT_UI_FORBIDDEN`) in `%APPDATA%\FlowKey\secrets.json`.
- `whisper-server.exe` binds strictly to `127.0.0.1` (never `0.0.0.0`), runs with `CREATE_NO_WINDOW`, is attached to a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object so it can never become an orphan, and is killed after **75 s** idle.

---

## 4. Wispr Flow+ Feature Matrix (Zero Cloud Tax Required)

| Feature | Behavior | Works Fully Offline? |
|---|---|---|
| **Whisper Hallucination Filter** | Drops known silence artifacts (`[BLANK_AUDIO]`, `(music)`, `[MUSIC]`, `(laughter)`, lone `Thank you for watching.`, `Thanks for watching!`) | Yes |
| **Voice Command Mode** | Activated via pill `Cmd` toggle OR wake prefix (`"flow command ..."`, `"hey flow ..."`): `delete last dictation`, `undo`, `select all`, `copy`, `paste`, `new line`, `uppercase`, `lowercase`, `title case`, `bullet list`, `numbered list`, `wrap quotes`, `wrap backticks`, `trim whitespace`, `delete selection`, or custom rewrite instruction (cloud LLM only when safe & enabled) | Yes (except LLM rewrite) |
| **Spoken Self-Correction / Backtrack** | Strips false starts before `"scratch that"`, `"actually wait,"`, `"no wait,"`, `"I mean,"`, `"never mind"` | Yes |
| **Filler Word Removal** | 4 levels: `Off`, `Light` (`um`, `uh`, `er`, `ah`), `Standard` (+ `hmm`, `erm`, sentence-leading `like`/`well`), `Aggressive` (+ mid-clause filler `you know`, `basically`, `literally`, `sort of`, `kind of`, `I mean`). Preserves code terms in IDE/Terminal | Yes |
| **Spoken Formatting & Smart Lists** | `"new line"`, `"new paragraph"`, `"bullet point"`, `"comma"`, `"period"`, `"question mark"`, `"exclamation point"`, `"open paren"`, `"close paren"`, `"colon"`, `"semicolon"`, `"dash"`, plus spoken numbered lists (`"first ... second ..."` / `"number one ... number two ..."`) | Yes |
| **Personal Dictionary** | Phonetic/alias replacements applied post-transcription AND top terms concatenated into Whisper `initial_prompt` (`<= 220` chars) so domain names, proper nouns, and tech jargon transcribe accurately on the first pass | Yes |
| **Voice Snippets** | Whole-phrase trigger expansion (e.g., `"my email"` -> address, `"calendar link"` -> URL) with case-insensitive matching and punctuation preservation | Yes |
| **Per-App Tone & Style Profiles** | `Terminal`: lowercase/no prose capitalization, strips trailing newlines; `Ide`: preserves casing & code identifiers; `Chat`: drops lone trailing period on short messages; `Email`/`Document`: sentence capitalization + terminal punctuation. Supports user `AppStyleRule` overrides | Yes |
| **Empty-Field UIA Smart Spacing** | Empty field -> no leading space + auto-cap; mid-sentence preceding text -> prepends single space; trailing whitespace/opening bracket -> no extra space; after `. ` / `! ` / `? ` / `\n` -> auto-cap | Yes |
| **Terminal / IDE Protection** | Strips trailing `\r`/`\n` (prevents accidental command execution!), flattens single-line terminal newlines, selects `Ctrl+Shift+V` for Windows Terminal/Alacritty/WezTerm, `Shift+Insert` for Mintty/ConEmu/CMD, `DirectUnicode` for short safe strings | Yes |
| **History & 1-Click Undo** | Local atomic `history.jsonl` (pruned to `max_entries`, default `500`), skipped on sensitive contexts, plus `Undo Last Dictation` | Yes |

---

## 5. Mouse-First Floating Pill UX (Direct2D, Non-Focus-Stealing)

Window flags: `WS_POPUP | WS_VISIBLE`, extended styles `WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`.
Handles `WM_MOUSEACTIVATE` by returning `MA_NOACTIVATE` so clicking ANY button on the pill keeps the user's cursor and selection intact in the target application.

```text
+-------------------------------------------------------------------+
| [::]  (● MIC / waveform)  [HYBRID]  [⌨]  [⌘]  [•••]               |
+-------------------------------------------------------------------+
  Drag   Toggle / Hold-Talk  Privacy  KB   Cmd  Quick Menu
```

- **Gestures on Mic button**:
  - Click (`< 350 ms` hold): Toggle start / stop dictation.
  - Press & hold (`>= 350 ms`): Push-to-talk (release stops & transcribes).
  - Optional Mouse Side Button (`XBUTTON2` by default) for one-hand push-to-talk/toggle.
- **Zero-Idle-CPU rendering**: Starts 30 fps `WM_TIMER` ONLY while `Recording` or `Transcribing`; kills timer immediately on returning to `Idle`.
- **Edge Snapping**: Dragging via grip strip snaps cleanly to the active monitor work-area bounds and persists `(pill_x, pill_y)` on exit.
- **Pre-warming Sidecar**: In `LocalOnly` or `HybridAuto` mode, starting recording immediately triggers `ensure_started_async()` so `whisper-server.exe` loads concurrently while the user speaks!

---

## 6. Broken Spacebar & Backspace Hardware Rescue

### A. `WH_KEYBOARD_LL` Chatter & Stuck-Key Debouncer (`flowkey-input/src/debouncer.rs`)
- Runs on a dedicated low-latency hook thread; toggleable in 1 click from the tray menu or settings.
- **CRITICAL BYPASS**: Checks `(kbd.flags & LLKHF_INJECTED) != 0` FIRST and immediately returns `CallNextHookEx` so FlowKey's Floating Keyboard and text injector are never interfered with.
- **Never swallows `WM_KEYUP` / `WM_SYSKEYUP`**: Only filters `WM_KEYDOWN` / `WM_SYSKEYDOWN`, ensuring a physical key is never stuck logically down.
- **Defaults tuned for failing laptop scissor switches**:
  - `space_chatter_ms = 65` (blocks mechanical bounce < 65 ms after previous down/up)
  - `space_block_autorepeat = true` (prevents a sticky Spacebar from flooding `          `)
  - `space_stuck_hold_ms = 380` (fallback cutoff if auto-repeat is enabled)
  - `backspace_chatter_ms = 75` (blocks accidental double-backspace)
  - `backspace_max_repeats_per_sec = 10` (human-readable delete speed when holding)
  - `backspace_max_burst = 18` (stops a stuck Backspace from wiping an entire document)
- Tracks live counters (`blocked_space_chatter`, `blocked_backspace_chatter`, `blocked_stuck_repeats`) surfaced in the tray tooltip and settings UI.

### B. Toggleable Direct2D Floating Keyboard (`flowkey-input/src/keyboard.rs`)
Toggled on/off with 1 click from the Floating Pill `[⌨]` button or system tray. Uses `WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` + `MA_NOACTIVATE` so clicking keys types straight into the focused editor/terminal/browser without losing focus!

1. **Compact Rescue Bar (`364 × 58 DIP`)** — Minimal screen footprint on a 14" display:
   `[ ␣ Space ] [ ⌫ Bksp ] [ ⌫ Word (Ctrl+Bksp) ] [ ↵ Enter ] [ ⇥ Tab ] [ ↶ Undo ] [ 📋 Paste ] [ 🎤 ] [ ⌨ Full ]`
2. **Full QWERTY (`668 × 232 DIP`)** — Complete mouse-typing fallback:
   Header strip (drag handle, `Compact`, `123`, `Mic`, `Close`) + 4 rows with extra-wide Spacebar, Backspace, Delete Word, sticky one-shot Shift/Ctrl/Alt (double-tap Shift locks Caps), Arrows, and Enter.
3. **Symbols & Numbers (`668 × 232 DIP`)** — Digits `1–0` and full coding/prose punctuation (`- / : ; ( ) $ & @ " . , ? ! ' [ ] { } # % ^ * + = _ \ | ~ < >`).

Hold-repeat (>450 ms) is enabled only on Backspace, Arrows, and Space when explicitly pressed by the mouse.

---

## 7. Local Whisper Sidecar (`whisper.cpp` v1.9.6) & Model Catalog

### N5030-Safe Static Cross-Compilation Flags
`ggml/CMakeLists.txt` sets `INS_ENB=ON` whenever `GGML_NATIVE=OFF`, silently enabling AVX/AVX2/FMA/F16C/BMI2 unless **every single one** is explicitly disabled!

Required N5030 static CMake flags:
```text
-DCMAKE_SYSTEM_NAME=Windows
-DCMAKE_BUILD_TYPE=Release
-DBUILD_SHARED_LIBS=OFF
-DGGML_NATIVE=OFF
-DGGML_SSE42=ON
-DGGML_AVX=OFF
-DGGML_AVX2=OFF
-DGGML_FMA=OFF
-DGGML_F16C=OFF
-DGGML_BMI2=OFF
-DGGML_AVX512=OFF
-DGGML_OPENMP=OFF
-DWHISPER_BUILD_EXAMPLES=ON
-DWHISPER_BUILD_SERVER=ON
-DWHISPER_BUILD_TESTS=OFF
```
Linked statically (`-static -static-libgcc -static-libstdc++ -Wl,-Bstatic -lwinpthread -Wl,-Bdynamic -lws2_32`) so zero MinGW runtime DLLs (`libgcc_s_seh-1.dll`, `libstdc++-6.dll`, `libwinpthread-1.dll`, `libgomp-1.dll`) are required on Windows.

Also ships a `universal-all-variants` preset (`-DGGML_NATIVE=OFF -DGGML_BACKEND_DL=ON -DGGML_CPU_ALL_VARIANTS=ON -DBUILD_SHARED_LIBS=ON`) in `scripts/build-whisper-windows.ps1` and GitHub Actions CI for machines with newer CPUs.

### Curated N5030 Model Catalog

| Model Filename | Disk Size | RAM Loaded | Typical N5030 Latency (5s clip, 3 threads) | Recommendation |
|---|---|---|---|---|
| `ggml-tiny.en-q5_1.bin` | ~32 MB | ~100–150 MB | Fastest (~1–2 s) | Best if RAM is very tight (4 GB) or quick short notes |
| `ggml-base.en-q5_1.bin` *(default)* | ~60 MB | ~160–240 MB | Fast (~2–4 s) | Best daily balance of accuracy & speed on N5030 |
| `ggml-small.en-q5_1.bin` | ~190 MB | ~380–520 MB | Slower (~6–12 s) | Highest local English accuracy; use when plugged in |
| `ggml-base-q5_1.bin` | ~60 MB | ~160–240 MB | Fast (~2–4 s) | Multilingual fallback |

---

## 8. Cloud BYOK Providers

| Provider | Endpoint | Default Model | Auth Header |
|---|---|---|---|
| Groq | `https://api.groq.com/openai/v1/audio/transcriptions` | `whisper-large-v3-turbo` | `Authorization: Bearer <key>` |
| OpenAI | `https://api.openai.com/openai/v1/audio/transcriptions` | `gpt-4o-mini-transcribe` | `Authorization: Bearer <key>` |
| Deepgram | `https://api.deepgram.com/v1/listen?model=<m>&smart_format=true&punctuate=true&language=<l>` | `nova-3` | `Authorization: Token <key>` |
| Custom OpenAI-Compat | `{custom_base_url}/audio/transcriptions` | user-configured | `Authorization: Bearer <key>` |

Windows builds use `ureq = "2.12"` with `native-tls` (OS SChannel) — no OpenSSL/NASM/aws-lc-rs dependency.

---

## 9. Verification & N5030 Safety Audit Protocol

1. **Automated Unit & Integration Tests** (`cargo test --workspace`):
   - `flowkey-core`: privacy air-gap classification, Luhn/SSN/token secret detection, Wispr Flow+ post-processing pipeline, dictionary prompt builder, snippets, voice commands, atomic TOML config & JSONL history.
   - `flowkey-engine`: audio resampling/VAD/WAV encoding, RFC 7578 multipart framing, mock `whisper-server` `/health`/`/inference`/`/load` + **idle process unload**, mock Groq/OpenAI/Deepgram/Custom/LLM HTTP tests, hard air-gap zero-request proof + cloud-to-local fallback.
   - `flowkey-input`: Spacebar/Backspace chatter & stuck-repeat debouncer, `is_injected` bypass, Compact/Full/Symbols floating keyboard hit-testing & sticky modifiers, UIA empty-field spacing & Terminal/IDE protection.
   - `flowkey-win32` & `flowkey-app`: theme/pill layout hit-testing, diagnostic CLI flags (`--version`, `--check-cpu`, `--dump-default-config`, `--self-test`).
2. **Release Cross-Compilation**:
   - `cargo build --release --target x86_64-pc-windows-gnu -p flowkey-app` with `target-feature=+sse4.2,-avx,-avx2,-fma,-f16c,-bmi2`, `opt-level = "z"`, `lto = true`, `strip = true`.
   - `scripts/build-whisper-n5030.sh` producing static `whisper-server.exe`.
3. **N5030 Binary Audit (`scripts/audit-n5030-binary.sh`) on BOTH `.exe` binaries**:
   - PE32+ x86-64 format confirmed.
   - Zero `lib*.dll` imports in PE import table.
   - Zero AVX / AVX2 / FMA / F16C / BMI1 / BMI2 opcodes in `objdump -d` instruction mnemonic column.
4. **Portable Release Packaging**:
   - `dist/FlowKey-v0.1.0-win64-n5030-portable.zip` + `dist/SHA256SUMS.txt`.
