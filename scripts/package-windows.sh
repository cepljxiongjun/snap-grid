#!/usr/bin/env bash
set -euo pipefail

VERSION="0.1.0"
TARGET="x86_64-pc-windows-gnu"
PKG_NAME="snap-grid-v${VERSION}-windows-x86_64"
STAGE_DIR="dist/${PKG_NAME}"
ZIP_PATH="dist/${PKG_NAME}.zip"

echo "==> Building snap-grid.exe (${TARGET}, release)..."
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
  cargo build --release --target "${TARGET}" -p app-desktop

EXE_PATH="target/${TARGET}/release/snap-grid.exe"
if [[ ! -f "${EXE_PATH}" ]]; then
  echo "ERROR: ${EXE_PATH} not found" >&2
  exit 1
fi

echo "==> Verifying PE32+ executable & DLL imports..."
file "${EXE_PATH}"
x86_64-w64-mingw32-objdump -p "${EXE_PATH}" | grep -E "DLL Name:" || true

echo "==> Packaging ${ZIP_PATH}..."
rm -rf "${STAGE_DIR}" "${ZIP_PATH}"
mkdir -p "${STAGE_DIR}"
cp "${EXE_PATH}" "${STAGE_DIR}/snap-grid.exe"
cp README.md "${STAGE_DIR}/README.md"

(cd dist && zip -r -9 "${PKG_NAME}.zip" "${PKG_NAME}")
ls -lh "${ZIP_PATH}"
echo "==> Done: ${ZIP_PATH}"
