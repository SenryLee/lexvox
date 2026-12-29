#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="0.1.0"
ARCH="$(uname -m)"
APP_NAME="LexVox"
EXEC_NAME="lexvox-app"
BUNDLE_ID="com.lexvox.app"

DIST_DIR="$ROOT/dist"
APP_DIR="$DIST_DIR/${APP_NAME}.app"
CONTENTS_DIR="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
RESOURCES_DIR="$CONTENTS_DIR/Resources"
DMG_PATH="$DIST_DIR/${APP_NAME}-${VERSION}-macos-${ARCH}.dmg"
ZIP_PATH="$DIST_DIR/${APP_NAME}-${VERSION}-macos-${ARCH}.zip"

SKIP_BUILD=0
if [[ "${1:-}" == "--skip-build" ]]; then
  SKIP_BUILD=1
fi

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
rm -rf "$APP_DIR" "$DMG_PATH" "$ZIP_PATH"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"

cp "$BIN_PATH" "$MACOS_DIR/$EXEC_NAME"
chmod 755 "$MACOS_DIR/$EXEC_NAME"

iconutil -c icns "$ICONSET_DIR" -o "$RESOURCES_DIR/${APP_NAME}.icns"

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
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
</dict>
</plist>
EOF

# 仅 ad-hoc 本地签名（未经 Developer ID 公证，换机分发前需正规签名）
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

echo "=== macOS packaging complete ==="
ls -lh "$APP_DIR" "$DMG_PATH" "$ZIP_PATH"
du -sh "$APP_DIR" "$DMG_PATH" "$ZIP_PATH"
