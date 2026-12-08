#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="$ROOT_DIR/macos-sensor/build"
OUT_BIN="$OUT_DIR/crispasr"

CRISPASR_REPO="https://github.com/CrispStrobe/CrispASR.git"
CRISPASR_TAG="v0.8.57"
CRISPASR_COMMIT="328e046a018610c4ac0354b1cc0d6fe2a9694f8e"

BUILD_SRC="${RUNNER_TEMP:-/tmp}/crispasr-src"
rm -rf "$BUILD_SRC"
mkdir -p "$BUILD_SRC"

echo "=== Cloning CrispASR ${CRISPASR_TAG} pinned at commit ${CRISPASR_COMMIT} ==="
git init -q "$BUILD_SRC"
git -C "$BUILD_SRC" remote add origin "$CRISPASR_REPO"
git -C "$BUILD_SRC" fetch --depth 1 origin "$CRISPASR_COMMIT"
git -C "$BUILD_SRC" checkout -q --detach FETCH_HEAD

ACTUAL_SHA="$(git -C "$BUILD_SRC" rev-parse HEAD)"
if [ "$ACTUAL_SHA" != "$CRISPASR_COMMIT" ]; then
  echo "ERROR: CrispASR commit verification failed! Expected ${CRISPASR_COMMIT}, got ${ACTUAL_SHA}" >&2
  exit 1
fi
echo "Verified CrispASR HEAD=${ACTUAL_SHA}"

git -C "$BUILD_SRC" submodule update --init --recursive --depth 1

cmake -S "$BUILD_SRC" -B "$BUILD_SRC/build" \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_OSX_ARCHITECTURES=arm64 \
  -DCMAKE_OSX_DEPLOYMENT_TARGET=13.0 \
  -DBUILD_SHARED_LIBS=OFF \
  -DGGML_METAL=ON \
  -DGGML_NATIVE=OFF \
  -DGGML_METAL_EMBED_LIBRARY=ON \
  -DGGML_BLAS=ON \
  -DGGML_BLAS_VENDOR=Apple \
  -DCRISPASR_C2PA_FETCH=OFF \
  -DCRISPASR_OPUS=OFF \
  -DCRISPASR_OPUS_FETCH=OFF \
  -DCRISPASR_BUILD_TESTS=OFF \
  -DCRISPASR_BUILD_SERVER=OFF

cmake --build "$BUILD_SRC/build" --target crispasr-cli -j "$(sysctl -n hw.logicalcpu)"

mkdir -p "$OUT_DIR"
cp "$BUILD_SRC/build/bin/crispasr" "$OUT_BIN"
strip -x "$OUT_BIN" || true
chmod 755 "$OUT_BIN"
rm -rf "$BUILD_SRC"
