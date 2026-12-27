#!/usr/bin/env bash
set -euo pipefail

# Package FlowKey v0.1.0 portable Windows x86_64 (Intel N5030 SSE4.2-safe) release zip
# and SHA256SUMS.txt into dist/.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

FLOWKEY_EXE="$REPO_ROOT/target/x86_64-pc-windows-gnu/release/flowkey.exe"
WHISPER_EXE="$REPO_ROOT/dist/bin/whisper-server.exe"
CONFIG_EXAMPLE="$REPO_ROOT/config.example.toml"
DOWNLOAD_SCRIPT="$REPO_ROOT/scripts/download-models.ps1"
README_FILE="$REPO_ROOT/README.md"
LICENSE_MIT="$REPO_ROOT/LICENSE-MIT"
LICENSE_APACHE="$REPO_ROOT/LICENSE-APACHE"

DIST_DIR="$REPO_ROOT/dist"
STAGING_ROOT="$DIST_DIR/staging"
STAGE_DIR="$STAGING_ROOT/FlowKey"
ZIP_NAME="FlowKey-v0.1.0-win64-n5030-portable.zip"
ZIP_PATH="$DIST_DIR/$ZIP_NAME"
SUMS_PATH="$DIST_DIR/SHA256SUMS.txt"

# Verify required executables and assets exist before staging
MISSING=0
for required in \
  "$FLOWKEY_EXE" \
  "$WHISPER_EXE" \
  "$CONFIG_EXAMPLE" \
  "$DOWNLOAD_SCRIPT" \
  "$README_FILE" \
  "$LICENSE_MIT" \
  "$LICENSE_APACHE"; do
  if [[ ! -f "$required" ]]; then
    echo "ERROR: Missing required file for packaging: $required" >&2
    MISSING=1
  fi
done

if [[ "$MISSING" -ne 0 ]]; then
  echo "HINT: Build flowkey.exe with 'cargo build --release --target x86_64-pc-windows-gnu -p flowkey-app'" >&2
  echo "      and whisper-server.exe with 'bash scripts/build-whisper-n5030.sh'." >&2
  exit 1
fi

for tool in zip sha256sum; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "ERROR: Required tool not found in PATH: $tool" >&2
    exit 1
  fi
done

rm -rf "$STAGE_DIR" "$ZIP_PATH"
mkdir -p "$STAGE_DIR/bin" "$STAGE_DIR/scripts"

cp "$FLOWKEY_EXE" "$STAGE_DIR/flowkey.exe"
cp "$WHISPER_EXE" "$STAGE_DIR/bin/whisper-server.exe"
cp "$CONFIG_EXAMPLE" "$STAGE_DIR/config.example.toml"
cp "$DOWNLOAD_SCRIPT" "$STAGE_DIR/scripts/download-models.ps1"
cp "$README_FILE" "$STAGE_DIR/README.md"
cp "$LICENSE_MIT" "$STAGE_DIR/LICENSE-MIT"
cp "$LICENSE_APACHE" "$STAGE_DIR/LICENSE-APACHE"

(
  cd "$STAGING_ROOT"
  zip -r -9 "$ZIP_PATH" "FlowKey"
)

(
  cd "$DIST_DIR"
  sha256sum "$ZIP_NAME" "bin/whisper-server.exe" > "$SUMS_PATH"
)

echo "[package-portable] Created $ZIP_PATH ($(stat -c%s "$ZIP_PATH") bytes)"
echo "[package-portable] Generated $SUMS_PATH:"
cat "$SUMS_PATH"
