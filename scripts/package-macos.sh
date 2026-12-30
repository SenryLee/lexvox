#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_NAME="LexVox"
EXEC_NAME="lexvox-app"
BUNDLE_ID="com.lexvox.app"
ARCH="$(uname -m)"

# 单一版本来源：从根 Cargo.toml [workspace.package] 读取 version
VERSION="$(
  awk '
    /^\[workspace\.package\]/ { in_ws = 1; next }
    /^\[/ { in_ws = 0 }
    in_ws && /^version[[:space:]]*=/ {
      gsub(/^version[[:space:]]*=[[:space:]]*"/, "", $0)
      gsub(/".*$/, "", $0)
      print $0
      exit
    }
  ' "$ROOT/Cargo.toml"
)"
if [[ -z "$VERSION" ]]; then
  echo "error: failed to parse workspace version from $ROOT/Cargo.toml" >&2
  exit 1
fi

TINYASR_LOCKED_REV="$(
  sed -n 's/.*TINYASR_LOCKED_REV: &str = "\([0-9a-f]\{40\}\)".*/\1/p' "$ROOT/crates/lexvox-asr/src/lib.rs" | head -n 1
)"
LEXICON_SOURCE_COMMIT="$(
  sed -n 's/.*LEXICON_SOURCE_COMMIT: &str = "\([0-9a-f]\{40\}\)".*/\1/p' "$ROOT/crates/lexvox-lexicon/src/corpus.rs" | head -n 1
)"
if [[ -z "$TINYASR_LOCKED_REV" || -z "$LEXICON_SOURCE_COMMIT" ]]; then
  echo "error: failed to extract locked revisions (TINYASR_LOCKED_REV='$TINYASR_LOCKED_REV', LEXICON_SOURCE_COMMIT='$LEXICON_SOURCE_COMMIT')" >&2
  exit 1
fi

# V1 已锁定并校验的中文模型包来源与逐文件 SHA-256（见 docs/v1-benchmark.md & docs/spec.md §4.5.6）
MODEL_ID="tinyasr-zh"
MODEL_HF_URL="https://huggingface.co/TelegramMessenger/TinyASR"
MODEL_HF_REV="0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239"
MODEL_FILES=(
  "zh.tzf.gz:37248428:533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59"
  "silero_vad.onnx.gz:1936861:4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13"
  "tinylid.bin.gz:3877996:40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876"
  "tinypar.tpar.gz:714826:cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50"
)

MODEL_SRC_DIR="${LEXVOX_BUILTIN_MODEL_DIR:-$HOME/Library/Application Support/LexVox/models/tinyasr-zh}"
SKIP_BUILD=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    --model-dir)
      if [[ $# -lt 2 ]]; then
        echo "error: --model-dir requires a path argument" >&2
        exit 1
      fi
      MODEL_SRC_DIR="$2"
      shift 2
      ;;
    -h|--help)
      echo "Usage: $0 [--skip-build] [--model-dir <path>]"
      echo "Env:   LEXVOX_BUILTIN_MODEL_DIR (default: ~/Library/Application Support/LexVox/models/tinyasr-zh)"
      exit 0
      ;;
    *)
      echo "error: unknown option '$1'" >&2
      exit 1
      ;;
  esac
done

file_size_bytes() {
  stat -f '%z' "$1"
}

file_sha256() {
  shasum -a 256 "$1" | awk '{print $1}'
}

verify_model_dir() {
  local dir="$1"
  local stage="$2"
  if [[ ! -d "$dir" ]]; then
    echo "error: [$stage] builtin model directory not found: $dir" >&2
    echo "hint: set LEXVOX_BUILTIN_MODEL_DIR or pass --model-dir pointing to the verified tinyasr-zh package" >&2
    exit 1
  fi
  for spec in "${MODEL_FILES[@]}"; do
    IFS=':' read -r fname expected_size expected_sha <<< "$spec"
    local fpath="$dir/$fname"
    if [[ ! -f "$fpath" ]]; then
      echo "error: [$stage] missing required model file: $fpath" >&2
      exit 1
    fi
    local actual_size actual_sha
    actual_size="$(file_size_bytes "$fpath")"
    actual_sha="$(file_sha256 "$fpath")"
    if [[ "$actual_size" != "$expected_size" ]]; then
      echo "error: [$stage] size mismatch for $fname: got $actual_size, expected $expected_size" >&2
      exit 1
    fi
    if [[ "$actual_sha" != "$expected_sha" ]]; then
      echo "error: [$stage] SHA-256 mismatch for $fname: got $actual_sha, expected $expected_sha" >&2
      exit 1
    fi
    echo "  [OK][$stage] $fname ($actual_size bytes) sha256=$actual_sha"
  done
}

echo "=== LexVox macOS packaging v${VERSION} (${ARCH}) ==="
echo "Source builtin model dir: $MODEL_SRC_DIR"
verify_model_dir "$MODEL_SRC_DIR" "pre-copy"

DIST_DIR="$ROOT/dist"
APP_DIR="$DIST_DIR/${APP_NAME}.app"
CONTENTS_DIR="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
RESOURCES_DIR="$CONTENTS_DIR/Resources"
BUILTIN_MODEL_DIR="$RESOURCES_DIR/models/builtin"
LICENSES_DIR="$RESOURCES_DIR/licenses"
DMG_PATH="$DIST_DIR/${APP_NAME}-${VERSION}-macos-${ARCH}.dmg"
ZIP_PATH="$DIST_DIR/${APP_NAME}-${VERSION}-macos-${ARCH}.zip"

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  (cd "$ROOT" && cargo build --release -p lexvox-app)
fi

BIN_PATH="$ROOT/target/release/$EXEC_NAME"
if [[ ! -x "$BIN_PATH" ]]; then
  echo "error: release binary not found at $BIN_PATH" >&2
  exit 1
fi

WORK_TMP="$(mktemp -d)"
trap 'rm -rf "$WORK_TMP"' EXIT

ICON_SRC="$ROOT/assets/design/logo/macos"
ICONSET_DIR="$WORK_TMP/${APP_NAME}.iconset"
mkdir -p "$ICONSET_DIR"
cp "$ICON_SRC/icon-16.png"   "$ICONSET_DIR/icon_16x16.png"
cp "$ICON_SRC/icon-32.png"   "$ICONSET_DIR/icon_16x16@2x.png"
cp "$ICON_SRC/icon-32.png"   "$ICONSET_DIR/icon_32x32.png"
cp "$ICON_SRC/icon-64.png"   "$ICONSET_DIR/icon_32x32@2x.png"
cp "$ICON_SRC/icon-128.png"  "$ICONSET_DIR/icon_128x128.png"
cp "$ICON_SRC/icon-256.png"  "$ICONSET_DIR/icon_128x128@2x.png"
cp "$ICON_SRC/icon-256.png"  "$ICONSET_DIR/icon_256x256.png"
cp "$ICON_SRC/icon-512.png"  "$ICONSET_DIR/icon_256x256@2x.png"
cp "$ICON_SRC/icon-512.png"  "$ICONSET_DIR/icon_512x512.png"
cp "$ICON_SRC/icon-1024.png" "$ICONSET_DIR/icon_512x512@2x.png"

mkdir -p "$DIST_DIR"
# 仅清理当前版本的产物，保留旧版本 dmg/zip 不覆盖
rm -rf "$APP_DIR" "$DMG_PATH" "$ZIP_PATH"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR" "$BUILTIN_MODEL_DIR" "$LICENSES_DIR"

cp "$BIN_PATH" "$MACOS_DIR/$EXEC_NAME"
chmod 755 "$MACOS_DIR/$EXEC_NAME"

iconutil -c icns "$ICONSET_DIR" -o "$RESOURCES_DIR/${APP_NAME}.icns"

# 1. 复制内置中文模型全套至 Contents/Resources/models/builtin/（spec §4.5.1 / §4.5.6）
for spec in "${MODEL_FILES[@]}"; do
  IFS=':' read -r fname _ _ <<< "$spec"
  cp "$MODEL_SRC_DIR/$fname" "$BUILTIN_MODEL_DIR/$fname"
  chmod 644 "$BUILTIN_MODEL_DIR/$fname"
done

# 2. 生成合规的 builtin/manifest.json 与 SHA256SUMS（权限 644，无执行位）
cat > "$BUILTIN_MODEL_DIR/manifest.json" <<EOF
{
  "id": "${MODEL_ID}",
  "display_name": "普通话模型（简/繁）",
  "engine": "tinyasr",
  "engine_version_range": ">=10.0 <11.0",
  "languages": ["zh-Hans", "zh-Hant"],
  "default_lang": "zh-Hans",
  "files": [
    {
      "path": "zh.tzf.gz",
      "sha256": "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59",
      "size_bytes": 37248428
    },
    {
      "path": "silero_vad.onnx.gz",
      "sha256": "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
      "size_bytes": 1936861
    },
    {
      "path": "tinylid.bin.gz",
      "sha256": "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876",
      "size_bytes": 3877996
    },
    {
      "path": "tinypar.tpar.gz",
      "sha256": "cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50",
      "size_bytes": 714826
    }
  ],
  "license": {
    "name": "Apache-2.0",
    "author": "TelegramMessenger / dkaraush (YODAS v3 CC BY 3.0; Silero VAD MIT)",
    "source_url": "${MODEL_HF_URL}"
  },
  "source": {
    "url": "${MODEL_HF_URL}",
    "revision": "${MODEL_HF_REV}"
  }
}
EOF
chmod 644 "$BUILTIN_MODEL_DIR/manifest.json"

: > "$BUILTIN_MODEL_DIR/SHA256SUMS"
for spec in "${MODEL_FILES[@]}"; do
  IFS=':' read -r fname _ expected_sha <<< "$spec"
  printf "%s  %s\n" "$expected_sha" "$fname" >> "$BUILTIN_MODEL_DIR/SHA256SUMS"
done
chmod 644 "$BUILTIN_MODEL_DIR/SHA256SUMS"

# 3. 复制后逐文件核对 SHA-256、大小与无执行位
echo "Verifying copied builtin model files..."
verify_model_dir "$BUILTIN_MODEL_DIR" "post-copy"
(cd "$BUILTIN_MODEL_DIR" && shasum -a 256 -c SHA256SUMS)
for f in "$BUILTIN_MODEL_DIR"/*; do
  if [[ -x "$f" ]]; then
    echo "error: builtin model file must not have execute permission: $f" >&2
    exit 1
  fi
done

# 4. 写入包内构建与版本绑定记录（应用、引擎、词库与内置模型成套绑定，spec §4.4 / §4.5.6）
BUILD_TIME_UTC="$(date -u +"%Y-%m-%dT%H:%M:%SZ")"
cat > "$RESOURCES_DIR/build-manifest.json" <<EOF
{
  "app_name": "${APP_NAME}",
  "app_version": "${VERSION}",
  "bundle_id": "${BUNDLE_ID}",
  "arch": "${ARCH}",
  "built_at_utc": "${BUILD_TIME_UTC}",
  "signing": "ad-hoc (not Developer ID notarized)",
  "engine": {
    "name": "tinyasr",
    "api_version": 10,
    "git_url": "https://github.com/dkaraush/tinyasr.git",
    "locked_rev": "${TINYASR_LOCKED_REV}"
  },
  "lexicon": {
    "name": "chinese-legal-terms",
    "license": "CC BY 4.0",
    "source_url": "https://github.com/SenryLee/chinese-legal-terms",
    "locked_commit": "${LEXICON_SOURCE_COMMIT}"
  },
  "builtin_model": {
    "id": "${MODEL_ID}",
    "relative_dir": "Contents/Resources/models/builtin",
    "source_url": "${MODEL_HF_URL}",
    "source_revision": "${MODEL_HF_REV}",
    "total_bytes": 43778111,
    "files": [
      {"path": "zh.tzf.gz", "size_bytes": 37248428, "sha256": "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59"},
      {"path": "silero_vad.onnx.gz", "size_bytes": 1936861, "sha256": "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13"},
      {"path": "tinylid.bin.gz", "size_bytes": 3877996, "sha256": "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876"},
      {"path": "tinypar.tpar.gz", "size_bytes": 714826, "sha256": "cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50"}
    ]
  }
}
EOF
chmod 644 "$RESOURCES_DIR/build-manifest.json"

# 5. 写入第三方许可与署名文件（置于 Contents/Resources/licenses/，与 builtin 模型目录分离）
cat > "$LICENSES_DIR/THIRD_PARTY_NOTICES.txt" <<EOF
LexVox (法锤语音输入法) v${VERSION} — Third-Party Licenses & Attributions
======================================================================

1. TinyASR (engine & quantized zh model)
   - Author: TelegramMessenger / dkaraush
   - Source: https://github.com/dkaraush/tinyasr (rev ${TINYASR_LOCKED_REV})
   - Models: ${MODEL_HF_URL} (rev ${MODEL_HF_REV})
   - License: Apache-2.0 (https://www.apache.org/licenses/LICENSE-2.0)

2. YODAS v3 Training Corpus Attribution (TinyASR acoustic model training data)
   - Source: ESPnet / YODAS v3
   - License: CC BY 3.0 (https://creativecommons.org/licenses/by/3.0/)

3. Silero VAD (silero_vad.onnx.gz)
   - Source: https://github.com/snakers4/silero-vad
   - License: MIT

4. chinese-legal-terms (23,762 legal terms / 17 sectors)
   - Author: SenryLee
   - Source: https://github.com/SenryLee/chinese-legal-terms (commit ${LEXICON_SOURCE_COMMIT})
   - License: CC BY 4.0 (see chinese-legal-terms-LICENSE.txt & chinese-legal-terms-NOTICE.txt)
   - Modifications: Deduplicated and compiled into TSV index at build time; runtime applies an
     auditable statutory normalization layer (e.g., 赠予 -> 赠与 in legal contexts).

5. pinyin (Rust crate 0.11)
   - Source: https://github.com/mozillazg/rust-pinyin
   - License: MIT
EOF
cp "$ROOT/assets/lexicon/LICENSE" "$LICENSES_DIR/chinese-legal-terms-LICENSE.txt"
cp "$ROOT/assets/lexicon/NOTICE" "$LICENSES_DIR/chinese-legal-terms-NOTICE.txt"
chmod 644 "$LICENSES_DIR"/*

# 6. 生成 Info.plist（含麦克风与原生对话框隐私用途说明）
cat > "$CONTENTS_DIR/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>zh_CN</string>
    <key>CFBundleDisplayName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleExecutable</key>
    <string>${EXEC_NAME}</string>
    <key>CFBundleIconFile</key>
    <string>${APP_NAME}</string>
    <key>CFBundleIdentifier</key>
    <string>${BUNDLE_ID}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>${APP_NAME}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSMicrophoneUsageDescription</key>
    <string>法锤语音输入法（LexVox）需要访问麦克风以进行全本地实时语音识别，音频默认不上传、不落盘。</string>
    <key>NSAppleEventsUsageDescription</key>
    <string>法锤语音输入法（LexVox）需要调起系统文件选择器以导入导出词表或选择缓存目录。</string>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
</dict>
</plist>
EOF
chmod 644 "$CONTENTS_DIR/Info.plist"

# 7. 放入模型与全部资源后执行 ad-hoc 深度签名并严格校验
#    注意：仅 ad-hoc 本地签名，未经 Apple Developer ID 公证，换机分发前需正规签名与公证
codesign --force --deep --sign - "$APP_DIR"
codesign --verify --deep --strict --verbose=2 "$APP_DIR"

STAGE_DIR="$WORK_TMP/dmg-stage"
mkdir -p "$STAGE_DIR"
ditto "$APP_DIR" "$STAGE_DIR/${APP_NAME}.app"
ln -s /Applications "$STAGE_DIR/Applications"

hdiutil create \
  -volname "$APP_NAME" \
  -srcfolder "$STAGE_DIR" \
  -ov \
  -format UDZO \
  "$DMG_PATH"

ditto -c -k --sequesterRsrc --keepParent "$APP_DIR" "$ZIP_PATH"

echo "=== macOS packaging complete (v${VERSION}) ==="
echo "NOTE: ad-hoc signed only (not Developer ID notarized)."
ls -lh "$APP_DIR" "$DMG_PATH" "$ZIP_PATH"
du -sh "$APP_DIR" "$DMG_PATH" "$ZIP_PATH"
