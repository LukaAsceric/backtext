#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="$ROOT_DIR/macos-sensor/build"
OUT_BIN="$OUT_DIR/backtext-macos-sensor"

mkdir -p "$OUT_DIR"

swiftc -O \
  -target arm64-apple-macos13.0 \
  "$ROOT_DIR/macos-sensor/Sources/main.swift" \
  -framework AppKit \
  -framework ApplicationServices \
  -framework CoreGraphics \
  -framework CoreImage \
  -framework CoreVideo \
  -framework ImageIO \
  -framework CoreAudio \
  -framework AudioToolbox \
  -framework CoreMedia \
  -framework AVFoundation \
  -framework Vision \
  -framework EventKit \
  -framework ScreenCaptureKit \
  -o "$OUT_BIN"

chmod 755 "$OUT_BIN"
