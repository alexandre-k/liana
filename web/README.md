# Liana in the browser

Work in progress: a browser version of Liana that friends can use, including on iPhone as a
home-screen web app.

**Rule for this directory:** only the user interface and the glue around it are new. Building,
signing-related checks and broadcasting of transactions, descriptors and coin selection all come
unchanged from the upstream `liana` and `lianad` crates, so this fork can be rebased on upstream
and pick up its security fixes.

## Layout

| Path | What it is |
| --- | --- |
| `core/` | `liana-web-core`: runs upstream `lianad` through its `embed` feature, without threads, in a WebAssembly (WASI) worker. Holds the browser-side Bitcoin backend: BIP157/158 compact block filters from your own node (`src/cbf.rs`). |
| `ui/` | `liana-web-ui`: spike rendering upstream `liana-ui` components with iced in the browser (WebGL). Sample data only. |
| `ledger/` | `liana-web-ledger`: Ledger signing over WebUSB (Chrome on Android, desktop Chrome and Edge). Uses Ledger's own `ledger_bitcoin_client` 0.6.2, the same crate and version desktop Liana uses through `async-hwi`; only the USB transport is new. |
| `scripts/` | Build and run helpers. |
| `BACKUP.md` | Design of the automatic encrypted backup to Google Drive and iCloud. |

Both crates are standalone Cargo workspaces, so the upstream root `Cargo.toml` is untouched.
Their `Cargo.lock` started as a copy of the root one, to keep dependency versions identical.

## Upstream changes

All in `lianad`, none of them changing behaviour on desktop:

- `src/embed.rs` (new, behind the off-by-default `embed` feature): start the daemon without
  threads or JSONRPC server, plug in a custom Bitcoin backend, and poll on demand.
- `src/lib.rs`: the `mod embed` line, and `#[cfg(not(target_family = "wasm"))]` on the
  Electrum backend, whose client needs OS sockets.
- `src/bitcoin/mod.rs`: the same `cfg` on the Electrum module and its trait implementation.
- `src/jsonrpc/server/mod.rs`: `#[cfg(windows)]` widened to `#[cfg(not(unix))]` on the
  placeholder `run` function.
- `Cargo.toml`: the `embed` feature, and `bdk_electrum` moved to non-WebAssembly targets.

## Phones: keyboard, copy and paste

iced draws Liana's screens on a canvas, and its browser backend has no on-screen keyboard or
clipboard support. `app/src/textbridge.rs` tells `app/static/textbridge.js` where the text fields
are; a tap on one focuses a hidden textarea, which brings up the phone's keyboard, and what is typed
or pasted there is forwarded to the canvas as key presses. Copy buttons write to the system
clipboard through `app/patches/window_clipboard` (iced's clipboard crate, with a browser backend
added; used only by the web build). On narrow screens the app is drawn at down to 75% size so that
Liana's desktop layouts fit.

## Network

`<meta name="liana-network">` in `app/index.html` sets the network the app opens on; it must match
the node. `build.sh` writes it from `LIANA_NETWORK` (`bitcoin`, `signet`, `testnet`, `testnet4`,
`regtest`; default `signet`).

## Your node

The wallet reads the chain from your own Bitcoin Core node, served under `node/` next to the app
(same origin, so no CORS and no credentials in the browser):

| Path | Served by |
| --- | --- |
| `node/rest/...` | Bitcoin Core's REST interface, proxied as is. The node needs `rest=1` and `blockfilterindex=1`. Used: `chaininfo.json`, `blockhashbyheight/<h>.bin`, `headers/<hash>.bin?count=<n>`, `blockfilter/basic/<hash>.bin`, `block/<hash>.bin`, `tx/<txid>.bin`. Only `GET`. |
| `POST node/broadcast` | A small proxy that passes the body (raw transaction hex) to `sendrawtransaction` and answers 200 with the txid, or an error status with bitcoind's message. Keeps RPC credentials on the server. |

A new wallet starts watching at the node's tip. Past transactions of an imported wallet are found
with Settings > Node > Blockchain rescan, like with upstream's bitcoind backend. First version
limits: incoming payments show once confirmed (the wallet's own transactions show right away),
and there's no mempool data for fee bumping.

To try the app without a node, `web/core`'s `testnode_server` serves the built app and a fake
signet node, with `POST /control/pay?address=..&sat=..` and `POST /control/mine?n=..`:

```sh
cd web/core && cargo run --bin testnode_server -- ../app/dist 8767
```

## Build and check the wallet core (WASI)

```sh
rustup target add wasm32-wasip1
export WASI_SDK=/path/to/wasi-sdk-25.0-x86_64-linux
. web/scripts/wasi-env.sh
cd web/core && cargo build --bin smoke --target wasm32-wasip1
mkdir -p /tmp/liana-web && node ../scripts/run-wasi.mjs \
  target/wasm32-wasip1/debug/smoke.wasm /tmp/liana-web /data/wallet
```

`smoke` starts upstream's daemon on an SQLite file, syncs a funded wallet from the mock
backend, creates and stores a spend, and creates a recovery transaction through the
timelocked path. It must end with `OK`.

## Signing devices

- **QR (iPhone and everywhere):** airgapped devices such as Coldcard Q, Jade, Keystone, Passport, SeedSigner, Krux. Not built yet.
- **Ledger over USB:** `web/ledger`. iOS has no WebUSB and Ledger has no camera, so this path needs Chrome on Android or a desktop browser with WebUSB. Web Bluetooth for Nano X, Stax and Flex is a later option (also not on iOS). `async-hwi` can't be reused as is because its Ledger support pulls in the native `hidapi` library, so `web/ledger/src/signer.rs` keeps the same thin glue it has (descriptor to wallet policy, signatures into the PSBT) on top of Ledger's client.

```sh
cd web/ledger && cargo test   # framing and wallet policy tests
cargo build --target wasm32-unknown-unknown
```

## Build the UI spike

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.129 --locked
# plus binaryen's wasm-opt on PATH: https://github.com/WebAssembly/binaryen/releases
web/ui/build.sh && python3 -m http.server -d web/ui/dist 8000
```

Serve `dist/` with gzip or brotli for `.wasm` (about 10 MB raw, 3.7 MB gzipped).

Rendering: iced needs its `wgpu` feature to draw on the GPU (WebGL2 in browsers); with only
`webgl` it silently falls back to the tiny-skia software renderer, which is very slow on phones.
Note for testing: Playwright's phone emulation reports a wrong `devicePixelContentBoxSize`, which
makes the UI look scaled up by the pixel ratio. Test with `deviceScaleFactor` and a plain viewport
(no `isMobile`), or on a real device.

The "Connect Ledger" button opens a Ledger over WebUSB and reads its master fingerprint through Ledger's Bitcoin client, to try the USB path on a real device.
