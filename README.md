# FlowKey

**FlowKey** is a lightweight, native Windows dictation and hardware key-rescue suite engineered specifically for **Rico's Lenovo IdeaPad 1 14IGL7 (`82V6`)** powered by the **Intel Pentium Silver N5030** (Gemini Lake Refresh, **SSE4.2 max** — no AVX/AVX2/FMA/F16C/BMI2).

- **Zero Electron / WebView2 / Python / Node**: pure Rust + Win32 + Direct2D (`~10–18 MB` idle RAM, `0%` idle CPU).
- **N5030-Safe Local Whisper Sidecar**: statically linked `whisper.cpp v1.9.6` (`whisper-server.exe`) compiled strictly for SSE4.2, bound to `127.0.0.1`, and automatically unloaded after **75 s** idle.
- **Hard Air-Gap Privacy Guard**: 1-click switch between `LOCAL`, `HYBRID`, and `CLOUD`, with automatic local lock on password fields, password managers, incognito windows, and secret patterns.
- **Spacebar & Backspace Hardware Rescue**: low-level chatter/stuck-key debouncer plus a non-focus-stealing Direct2D Floating Keyboard.

---

## Quick Start (Lenovo IdeaPad 1 14IGL7 / N5030)

1. Extract `FlowKey-v0.1.0-win64-n5030-portable.zip` to a folder such as `C:\Tools\FlowKey\`.
   The folder should contain `flowkey.exe` and `bin\whisper-server.exe`.
2. Download a local Whisper model (recommended default: `base`, ~60 MB):
   ```powershell
   powershell -ExecutionPolicy Bypass -File .\scripts\download-models.ps1 -Model base
   ```
3. *(Optional)* Copy `config.example.toml` to `%APPDATA%\FlowKey\config.toml` if you want to customize settings ahead of time.
4. Launch `flowkey.exe`. The non-focus-stealing **Floating Pill** and system tray icon appear immediately.

---

## Model Download (`download-models.ps1`)

Models are saved to `%APPDATA%\FlowKey\models\`:

| Preset | File | Disk Size | Active RAM | Typical N5030 Speed (5 s clip, 3 threads) | Best For |
|---|---|---|---|---|---|
| `tiny` | `ggml-tiny.en-q5_1.bin` | ~32 MB | ~100–150 MB | ~1–2 s | Tight 4 GB RAM or rapid short notes |
| `base` *(default)* | `ggml-base.en-q5_1.bin` | ~60 MB | ~160–240 MB | ~2–4 s | Best daily accuracy/speed balance on N5030 |
| `small` | `ggml-small.en-q5_1.bin` | ~190 MB | ~380–520 MB | ~6–12 s | Highest local English accuracy (AC power) |
| `multilingual` | `ggml-base-q5_1.bin` | ~60 MB | ~160–240 MB | ~2–4 s | Non-English / mixed-language dictation |

```powershell
# Default (ggml-base.en-q5_1.bin)
.\scripts\download-models.ps1

# Choose another preset or force re-download
.\scripts\download-models.ps1 -Model tiny
.\scripts\download-models.ps1 -Model small -Force
```

> **Note:** `whisper-server.exe` runs with `threads = 3` by default so 1 core on the 4-core N5030 remains free for Windows and UI responsiveness, and unloads completely after `idle_unload_secs = 75` to return 100% of model RAM.

---

## Privacy Modes (`LOCAL` / `HYBRID` / `CLOUD`)

Click the mode badge on the Floating Pill (or use the tray menu) to cycle modes:

| Pill Badge | Config Value | Behavior |
|---|---|---|
| **LOCAL** (Green) | `"LocalOnly"` | **Hard air-gap.** Zero network calls ever; routes exclusively to `127.0.0.1` `whisper-server.exe` and disables cloud LLM polish. |
| **HYBRID** (Teal, default) | `"HybridAuto"` | Uses fast Cloud STT when the active app/field is safe and an API key is configured; automatically switches to Local on sensitive contexts or offline/error fallback. |
| **CLOUD** (Blue) | `"CloudFast"` | Uses Cloud STT for maximum speed on N5030; **Sensitive Context Guard still forces Local** on password fields, password managers (`1password`, `bitwarden`, `keepassxc`, etc.), incognito windows, financial/auth titles, or detected secret patterns (`sk-...`, `ghp_...`, `AKIA...`, SSNs, Luhn card numbers, PEM keys). |

- Captured audio stays strictly in RAM and is discarded immediately after transcription (no `.wav` files written to disk).
- Sensitive captures are automatically excluded from `%APPDATA%\FlowKey\history.jsonl`.

---

## Floating Pill & Mouse Controls

```text
+-------------------------------------------------------------------+
| [::]  (● MIC / waveform)  [HYBRID]  [⌨]  [⌘]  [•••]               |
+-------------------------------------------------------------------+
  Drag   Toggle / Hold-Talk  Privacy  KB   Cmd  Quick Menu
```

- **Non-focus-stealing (`WS_EX_NOACTIVATE` / `MA_NOACTIVATE`)**: clicking any button keeps your cursor and text selection intact in your active app.
- **Click Mic (`< 350 ms`)**: toggle start / stop dictation.
- **Press & Hold Mic (`>= 350 ms`)**: push-to-talk (release to stop & transcribe).
- **Mouse Side Button**: `XButton2` (forward thumb button) works as a one-hand hotkey by default (`hotkey_mouse_xbutton = 2`; set `null` in `config.toml` to disable).
- **Drag `[::]`**: reposition anywhere on screen; snaps to monitor work-area edges and remembers position.
- **Click `[⌘]`**: toggle Voice Command Mode (or speak `"flow command ..."` / `"hey flow ..."`).

---

## Spacebar / Backspace Rescue & Floating Keyboard

FlowKey includes two complementary defenses for worn IdeaPad scissor switches:

1. **Low-Level Hardware Debouncer (`[input_rescue]` in `config.toml`)**:
   - Filters mechanical bounce on Space (`space_chatter_ms = 65`) and Backspace (`backspace_chatter_ms = 75`).
   - Blocks runaway Spacebar auto-repeat (`space_block_autorepeat = true`) and caps Backspace repeat speed/burst (`10/sec`, max `18` per hold) so a stuck key cannot flood whitespace or wipe a document.
   - Immediately bypasses injected events (`LLKHF_INJECTED`) and never drops `WM_KEYUP` events.
2. **Toggleable Direct2D Floating Keyboard (`[⌨]` on the pill or tray menu)**:
   - **Compact Rescue Bar (`364 × 58 DIP`)**: `Space`, `Bksp`, `Word (Ctrl+Bksp)`, `Enter`, `Tab`, `Undo`, `Paste`, `Mic`, `Full`.
   - **Full QWERTY (`668 × 232 DIP`)**: full mouse-clickable keyboard with sticky one-shot `Shift`/`Ctrl`/`Alt` (double-tap `Shift` for Caps).
   - **Symbols (`668 × 232 DIP`)**: digits `1–0` and coding/prose punctuation.

---

## Cloud BYOK Keys (Groq / OpenAI / Deepgram / Custom)

You can store Bring-Your-Own-Key credentials encrypted per-user via Windows **DPAPI** (`%APPDATA%\FlowKey\secrets.json`) from the FlowKey Settings dialog, or pass environment variables:

| Provider | Default Model | Environment Variable |
|---|---|---|
| **Groq** *(default)* | `whisper-large-v3-turbo` | `GROQ_API_KEY` |
| **OpenAI** | `gpt-4o-mini-transcribe` | `OPENAI_API_KEY` |
| **Deepgram** | `nova-3` | `DEEPGRAM_API_KEY` |
| **Custom OpenAI-Compat** | user-configured (`custom_base_url`, `custom_model`) | configured via Settings / DPAPI |

Optional cloud LLM transcript polishing (`enable_llm_polish = true`) is disabled by default and is strictly blocked whenever `LocalOnly` or a sensitive context is active.

---

## Troubleshooting

- **Windows SmartScreen ("Windows protected your PC")**: Click **More info** → **Run anyway**. Portable unsigned builds trigger SmartScreen on first launch.
- **Microphone Permission**: In Windows **Settings → Privacy & security → Microphone**, ensure **Microphone access** and **Let desktop apps access your microphone** are turned **On**, and confirm your default recording device in Sound settings.
- **Crash `0xC000001D` (`STATUS_ILLEGAL_INSTRUCTION`) on N5030**: The Intel Pentium Silver N5030 supports **SSE4.2** only — any stock Whisper binary compiled with AVX/AVX2/FMA/F16C/BMI2 will crash on launch or inference. Always use the `whisper-server.exe` built by `scripts/build-whisper-n5030.sh` (or `build-whisper-windows.ps1 -Preset n5030-sse42`) and verify with `scripts/audit-n5030-binary.sh`.
- **Sidecar Won't Start**: Confirm `bin\whisper-server.exe` sits beside `flowkey.exe` (or update `local.sidecar_path` in `%APPDATA%\FlowKey\config.toml`) and that a `.bin` model exists in `%APPDATA%\FlowKey\models\`.

---

## Building from Source

### Linux Cross-Compile (MinGW-w64 N5030 Static)

```bash
# 1. Run tests & lints
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# 2. Build flowkey.exe (SSE4.2-constrained via .cargo/config.toml)
cargo build --release --target x86_64-pc-windows-gnu -p flowkey-app

# 3. Build N5030-safe static whisper-server.exe (whisper.cpp v1.9.6)
bash scripts/build-whisper-n5030.sh

# 4. Audit both binaries for PE32+ x86-64, zero lib*.dll imports, and zero AVX/BMI opcodes
bash scripts/audit-n5030-binary.sh target/x86_64-pc-windows-gnu/release/flowkey.exe
bash scripts/audit-n5030-binary.sh dist/bin/whisper-server.exe

# 5. Create portable release zip + SHA256SUMS.txt
bash scripts/package-portable.sh
```

### Native Windows MSVC Build

```powershell
# Rust app
cargo build --release --target x86_64-pc-windows-msvc -p flowkey-app

# Whisper sidecar: N5030 SSE4.2 static preset
.\scripts\build-whisper-windows.ps1 -Preset n5030-sse42

# Or universal all-variants dynamic preset (for newer AVX/AVX2 CPUs)
.\scripts\build-whisper-windows.ps1 -Preset all-variants
```

---

## License

Dual-licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE).
