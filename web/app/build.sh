#!/bin/sh
# Browser build of Liana's own GUI (web/app) and of the daemon worker module (web/core) into
# web/app/dist. Needs: WASI_SDK (wasi-sdk 25), rustup targets wasm32-unknown-unknown and
# wasm32-wasip1, wasm-bindgen-cli 0.2.129, and binaryen's wasm-opt on PATH.
set -eu
cd "$(dirname "$0")"
. ../scripts/wasm-web-env.sh
cargo build --release --target wasm32-unknown-unknown
(cd ../core && . ../scripts/wasi-env.sh && cargo build --release --target wasm32-wasip1 --lib)
rm -rf dist && mkdir -p dist
wasm-bindgen --target web --no-typescript --out-dir dist \
  target/wasm32-unknown-unknown/release/liana-web-app.wasm
cp ../core/target/wasm32-wasip1/release/liana_web_core.wasm dist/
for f in dist/liana-web-app_bg.wasm dist/liana_web_core.wasm; do
  wasm-opt -O3 --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
    --enable-mutable-globals -o "$f" "$f"
done
# LIANA_NETWORK: the network of the node the app is deployed with (default: signet).
# LIANA_GOOGLE_CLIENT_ID: OAuth client ID for wallet backups to Google Drive (default: none, no
# Google Drive backup). The server must also answer gdrive/token and gdrive/refresh (web/README.md).
# LIANA_ICLOUD_BACKUP: backup file saved to iCloud Drive or Proton Drive (share sheet, save
# dialog or download): empty (default) or "on" for every browser, "ios" for iPhones and iPads
# only, "off" for none.
sed -e "s/name=\"liana-network\" content=\"[a-z0-9]*\"/name=\"liana-network\" content=\"${LIANA_NETWORK:-signet}\"/" \
  -e "s/name=\"liana-google-client-id\" content=\"[^\"]*\"/name=\"liana-google-client-id\" content=\"${LIANA_GOOGLE_CLIENT_ID:-}\"/" \
  -e "s/name=\"liana-icloud-backup\" content=\"[a-z]*\"/name=\"liana-icloud-backup\" content=\"${LIANA_ICLOUD_BACKUP:-}\"/" \
  index.html > dist/index.html
cp -r static/* dist/
# Build version, from the content of every file: index.html loads the scripts, the worker and both
# WebAssembly modules with "?v=<version>", so a cached file of another build is never used.
version=$(find dist -type f ! -name index.html | sort | xargs cat | sha256sum | cut -c1-16)
sed -i "s/?v=dev\"/?v=${version}\"/g" dist/index.html
grep -q "?v=${version}\"" dist/index.html
ls -l dist
