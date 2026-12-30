<div align="center">

<img src="assets/design/logo/a-mascot-512.png" alt="LexVox" width="96" />

# LexVox (法锤语音输入法)

**Real-time on-device dictation for legal professionals**

[简体中文](README.md) | **English**

[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)
[![Release](https://img.shields.io/badge/Release-v0.1.5-crimson.svg)](https://github.com/SenryLee/lexvox/releases/tag/v0.1.5)
[![Platform](https://img.shields.io/badge/macOS-arm64%20Trial--Ready-success.svg)](#installation)
[![Windows](https://img.shields.io/badge/Windows-x64%20Experimental-orange.svg)](#installation)

</div>

> [!NOTE]
> **Release Status (`v0.1.5` Early Exploratory Release)**: **macOS (Apple Silicon) is ready for daily trial use**; **Windows x64 is an experimental CI build that has not yet been verified on real Windows hardware**. LexVox is actively iterating toward higher recognition accuracy, notarized/signed installers on both platforms, and broader language coverage (see [Roadmap](#roadmap)).

---

## Screenshots

| Pixel Gavel Robot Brand | Settings (Listen & Trigger Key) | Models (Bundled Mandarin Out-of-the-Box) |
| :---: | :---: | :---: |
| ![Brand Mascot](assets/design/logo/preview.png) | ![Settings Overview](docs/v4-settings-overview.png) | ![Built-in Model Loaded](docs/v5-clean-home-models.png) |

---

## Features

- **Global Hotkey Activation**: `Fn / Globe` by default on macOS (with simultaneous `Option + Space` fallback and optional single-key `Right Option`); experimental `Right Ctrl` / `Ctrl + Space` on Windows. Supports hybrid tap-to-lock / hold-to-talk (`300 ms` threshold) as well as dedicated hold or toggle modes.
- **Speaking-Only Bottom Robot Indicator**: Red-and-white pixel gavel robot with 5 distinct states (idle / listening waveform bounce / processing / happy done / error alert). Appears **only while speaking** anchored bottom-center above the Dock; displays an attached "Done" bubble for ~1.2 s, then collapses and hides completely so zero floating icon remains when idle.
- **Direct Cursor-Level Streaming Input**: Streams minimal-diff incremental text directly into the currently focused input field at the caret instead of using a large preview window. Final statutory legal corrections and spoken cleanup are applied in-place within the active session span, aborting cleanly if you switch windows or move the caret manually.
- **Legal Lexicon Correction & Article Number Restoration**: Bundles 23,762 Chinese legal terms across 17 domains with 32-phrase decoder biasing, auditable homophone/near-homophone legal correction (e.g., `赠予 → 赠与`), statutory article number restoration (`第356条 → 第三百五十六条`) while preserving dates/amounts/case numbers, plus 3-tier conservative spoken-language polishing (`Off` / `Light [Recommended]` / `Standard`) to remove fillers and stutters.
- **Custom Dictionary & English Proper-Noun Aliases**: Add/import/export personal terms (higher priority than built-in lexicon), maintain a correction blacklist, and register English proper-noun alias mappings.
- **Hot-Pluggable Models**: Ships with the Mandarin (`tinyasr-zh`) model bundled for offline zero-download startup. Drop Cantonese, English, or other TinyASR-compatible packages into the user models folder for verified hot-switching without restarting.
- **Privacy-First & Configurable Cache**: Audio caching is off by default (nothing uploaded, nothing saved to disk). If opted in, users control cache directory, retention days/size/count, clear-on-exit, and local 4-stage correction audit logs.
- **Full 9-Tab Native Settings UI**: General, Listen (with single-page 3-step permissions checklist), Models, Lexicon, Input & Injection, Duration, Cache & History, Advanced (with raw hotkey diagnostics), and About.

---

## Measured Strengths

> All figures below were measured on **Apple M1 Pro (macOS arm64, release build)**. See [v1-benchmark.md](docs/v1-benchmark.md) and [v5-hotfix-0.1.5-report.md](docs/v5-hotfix-0.1.5-report.md) for methodology and raw logs.

- **100% On-Device Offline Privacy**: Audio capture, acoustic decoding, legal post-processing, and audit storage run strictly locally with zero cloud calls.
- **Low Resident Memory Footprint**: ~**119 MB** `phys_footprint` (`71.3 MB` RSS) after 60 s hot idle with the Mandarin model loaded; ~**60 MB** pure idle before model load; **156–159 MB** peak during active listening and streaming recognition (well within the 220 MB budget).
- **Near-Zero Idle Power Draw**: Event-driven scheduling with zero caret polling and a hidden idle viewport. Measured over 60 seconds of continuous quiet idle: **+0.16 s** CPU time delta (**0.26%** avg CPU), **`IDLEW = 0/s`**, and zero macOS `pmset` prevent-sleep assertions.
- **Fast First-Response & Streaming Latency**: Hotkey-to-listening first frame measured at **7.5–7.9 ms** when warm; streaming first-word latency **~0.37–0.66 s** (`370 ms` in `low_cpu=false` benchmark; `654–659 ms` in default `low_cpu=true` 640 ms step mode; RTF `0.10–0.14`).
- **Auditable Legal Accuracy with Zero False Edits**: On the quiet-speech (`-20 dB`) multi-voice legal benchmark, CER drops from `24.72%` to **`19.21%`** (neural `Tingting` voice reaches `1.25%` no-punctuation CER); recommended `Light` spoken polishing removes **92.0%** of fillers/stutters while keeping false edits on 60 + 40 clean legal guard sentences at **0.00%**.
- **Single Native Rust Binary**: No Python, Electron, or Docker runtime required.

---

## Known Limitations

We prefer transparent disclosure over marketing claims:

1. **Early Exploratory Release**: `v0.1.5` is an early build and has not yet undergone broad multi-machine soak testing.
2. **No Intra-Sentence Chinese-English Code-Switching**: Sessions run a single-language model. Registered English proper nouns can be restored via the alias table, while unregistered inline English may be transliterated and need manual edits.
3. **Mandarin Bundled Only**: Mandarin (`zh-Hans` / `zh-Hant`) is bundled out of the box; Cantonese (`yue`) and English (`en`) require placing compatible TinyASR packages in the models directory and have different recognition characteristics.
4. **macOS Ad-Hoc Signed (Not Notarized)**: Releases are currently ad-hoc signed without an Apple Developer ID. First launch may require **Right-Click → Open** past Gatekeeper, and **upgrading versions changes the binary `CDHash`, requiring a one-time re-check of macOS permissions** (permanent fix requires Apple Developer Program enrollment; see [Roadmap](#roadmap)).
5. **Windows Build Unverified on Real Hardware**: The Windows x64 ZIP is built via GitHub Actions CI only. Its `WH_KEYBOARD_LL` hotkey hook, `SendInput` injection, and WASAPI audio paths are **experimental** and have not been tested on a physical Windows PC.
6. **No LLM Post-Editing**: Spoken cleanup and legal normalization are rule-based only (an optional local hook script interface is available and disabled by default).
7. **Third-Party Keyboard `Fn` Compatibility**: Some external keyboards do not emit standard macOS `Fn` key events. The built-in `Advanced → Permissions & Diagnostics` panel exposes live raw key counters and one-click fallback to `Option + Space` or `Right Option`.
8. **Far-Field Noise & Accent Sensitivity**: A 74M-parameter INT4 model degrades in far-field audio, noisy rooms, strong regional accents, or very rapid speech. A 10-sentence real-voice legal reading script is included at [`docs/human-cer-reading-script.md`](docs/human-cer-reading-script.md) for real-human CER evaluation.

---

## Installation

### macOS (Apple Silicon — Daily Trial)

1. Download **`LexVox-0.1.5-macos-arm64.dmg`** (or `.zip`) from [GitHub Releases](https://github.com/SenryLee/lexvox/releases/tag/v0.1.5).
2. Open the `.dmg` and drag **`LexVox.app`** into **`/Applications`** (quit any previous version first and replace).
3. On first launch, **Right-Click → Open** `/Applications/LexVox.app` to bypass Gatekeeper for an ad-hoc build.
4. Open **Settings → Listen → System Permissions Checklist** and grant all **3 permissions**, then restart LexVox once:
   - **Microphone**: Required for on-device speech capture (recording fails immediately if denied).
   - **Accessibility**: Required to stream text directly at the cursor in target apps (falls back to clipboard paste if denied).
   - **Input Monitoring**: Required to detect global trigger keys (`Fn` / `Option + Space`) while using other apps.
   - *Upgrade note*: If macOS still shows an old `LexVox` entry ticked but the app reports unauthorized (stale `CDHash`), select the old entry, click **`−`** to remove it, click **`+`** to re-add `/Applications/LexVox.app`, and restart.

### Windows x64 (Experimental — Unverified on Real Hardware)

1. Download **`LexVox-0.1.5-windows-x64.zip`** from [GitHub Releases](https://github.com/SenryLee/lexvox/releases/tag/v0.1.5).
2. Extract to a local folder (keeping `lexvox-app.exe` alongside `models\builtin\`) and run `lexvox-app.exe`.
3. *Notice*: Unsigned experimental builds may trigger Windows SmartScreen or antivirus false positives and have not been verified on physical Windows machines.

---

## Usage

- **Trigger & Rhythm**:
  - Default **Hybrid mode** (`300 ms` threshold): **hold to speak, release to stop**; **short tap to lock listening**, short tap again to stop.
  - Pausing for `1.6 s` or stopping finalizes the utterance and applies in-place legal correction and spoken cleanup.
- **Bottom Pixel Robot States** (visible only while speaking, hidden when idle):
  - **Listening**: Subtle bounce with live red-and-white audio-level waveform bars;
  - **Processing**: Thinking expression while finalizing decoding and post-processing;
  - **Done**: Happy `^ ^` eyes + attached "Done" bubble for ~`1.2 s`, then auto-hides completely;
  - **Error**: Alert eyes + attached error bubble with exact failure details and clickable `×` dismiss (error archived in Diagnostics).
- **Default User Models Folder** (drop TinyASR packages with `manifest.json` for hot-switching):
  - **macOS**: `~/Library/Application Support/LexVox/models`
  - **Windows**: `%LOCALAPPDATA%\LexVox\models`
- **Custom Lexicon & Spoken Polish**: Tray menu → **Settings → Lexicon** to switch spoken polish strength (`Off` / `Light [Recommended]` / `Standard`), manage custom Chinese legal terms, English aliases, blacklist rules, and JSON/TXT import/export.

---

## Building from Source

### Prerequisites
- [rustup](https://rustup.rs/) with a stable Rust toolchain supporting **Edition 2024** (tested with Rust 1.95+);
- Xcode Command Line Tools on macOS, or Visual Studio Build Tools (MSVC) on Windows.

### Commands

```bash
# Run full workspace test suite (95 tests)
cargo test --workspace

# Lint with zero warnings
cargo clippy --workspace --all-targets -- -D warnings

# Build release binary
cargo build --release -p lexvox-app
```

### Packaging
- **macOS (bundles & SHA-256 verifies `tinyasr-zh`, creates `.dmg` and `.zip`)**:
  ```bash
  LEXVOX_BUILTIN_MODEL_DIR="/path/to/tinyasr-zh" ./scripts/package-macos.sh
  ```
- **Windows**:
  - Automated via [`.github/workflows/release.yml`](.github/workflows/release.yml) on `windows-latest`;
  - Or build locally on Windows MSVC with `cargo build --release -p lexvox-app` (`#[cfg(windows)]` selects WASAPI, `WH_KEYBOARD_LL`, and `SendInput`).

---

## Project Structure

9-crate Rust workspace:

| Crate | Responsibility |
|---|---|
| [`crates/lexvox-app`](crates/lexvox-app) | Native system tray, speaking-only bottom pixel robot indicator, and 9-tab `egui`/`eframe` settings UI |
| [`crates/lexvox-core`](crates/lexvox-core) | Dictation state machine, dual-channel VAD endpointing, minimal-diff throttled streaming, and adaptive idle backoff |
| [`crates/lexvox-asr`](crates/lexvox-asr) | Direct TinyASR API v10 adapter, single-language streaming session, and engine isolation traits |
| [`crates/lexvox-models`](crates/lexvox-models) | Built-in/user directory scanner, SHA-256 manifest verifier, 9 reason codes, and atomic switch-with-rollback |
| [`crates/lexvox-audio`](crates/lexvox-audio) | `cpal` microphone capture, resampling, `StreamingAgc`, ring buffer, and WAV file test source |
| [`crates/lexvox-hotkey`](crates/lexvox-hotkey) | Hybrid/hold/toggle trigger state machine, lock-free raw key diagnostics, and macOS/Windows hooks |
| [`crates/lexvox-inject`](crates/lexvox-inject) | Active session span tracker, cursor-level streaming injection, focus-change circuit breaker, secure-field guard, and clipboard fallback |
| [`crates/lexvox-lexicon`](crates/lexvox-lexicon) | 23,762-term legal lexicon, 32-phrase biasing, homophone/English-alias correction, statutory number restoration, and P6 spoken polish |
| [`crates/lexvox-store`](crates/lexvox-store) | Persistent config with corruption recovery, custom lexicon/blacklist, 5-axis cache cleanup, and redacted diagnostics |

---

## Roadmap

- [ ] **Apple Developer ID Signing & Notarization**: Eliminate per-upgrade permission re-checks and Gatekeeper prompts
- [ ] **Real Windows Hardware Verification**: End-to-end validation of WASAPI, `WH_KEYBOARD_LL`, UIPI/secure fields, and signed installer on physical Windows PCs
- [ ] **Intra-Sentence Chinese-English Code-Switching**: Evaluate lightweight multilingual / two-stage architectures per `docs/spec.md`
- [ ] **Real-Human Legal CER Benchmark**: Collect real-voice recordings using [`docs/human-cer-reading-script.md`](docs/human-cer-reading-script.md)
- [ ] **Broader Hot-Pluggable Model Support**: Streamlined Cantonese (`yue`), English, and additional language switching

---

## License & Acknowledgments

- Licensed under the **[Apache License 2.0](LICENSE)**, aligned with the upstream TinyASR engine and quantized weights.
- Full third-party attributions are documented in **[`docs/THIRD_PARTY_NOTICES.md`](docs/THIRD_PARTY_NOTICES.md)**:
  - **[TinyASR](https://github.com/dkaraush/tinyasr)** (`c2e03f2`, Apache-2.0) and **[TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR)** quantized Mandarin model (`0b8ad96`, Apache-2.0; trained on [YODAS v3](https://huggingface.co/datasets/espnet/yodas3) CC BY 3.0; VAD via [Silero VAD](https://github.com/snakers4/silero-vad) MIT);
  - **[chinese-legal-terms](https://github.com/SenryLee/chinese-legal-terms)** by **SenryLee** (23,762 Chinese legal terms, **[CC BY 4.0](assets/lexicon/LICENSE)**; see [`assets/lexicon/NOTICE`](assets/lexicon/NOTICE));
  - Built with [`egui` / `eframe`](https://github.com/emilk/egui), [`cpal`](https://github.com/RustAudio/cpal), [`tray-icon`](https://github.com/tauri-apps/tray-icon), and [`rust-pinyin`](https://github.com/mozillazg/rust-pinyin).
