#!/bin/sh
# Optimized browser build of the UI into web/ui/dist.
# Needs: rustup target wasm32-unknown-unknown, wasm-bindgen-cli 0.2.129, and binaryen's wasm-opt
# (https://github.com/WebAssembly/binaryen/releases) on PATH.
# Serve dist/ with Content-Type application/wasm for .wasm, and gzip or brotli compression.
set -eu
cd "$(dirname "$0")"
cargo build --release --target wasm32-unknown-unknown
rm -rf dist && mkdir -p dist
wasm-bindgen --target web --no-typescript --out-dir dist \
  target/wasm32-unknown-unknown/release/liana-web-ui.wasm
wasm-opt -O3 --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
  --enable-mutable-globals -o dist/liana-web-ui_bg.wasm dist/liana-web-ui_bg.wasm
cp index.html dist/
ls -l dist
