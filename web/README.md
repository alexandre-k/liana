# Liana in the browser

A browser version of Liana that friends can use, including on iPhone as a home-screen web app.
It is Liana's own desktop GUI (`liana-gui`) and daemon (`lianad`), built for WebAssembly.

**Rule for this fork:** building, checking and broadcasting transactions, descriptors, coin
selection, recovery paths and every screen come unchanged from upstream. What is new is the
platform glue a browser needs: storage, a worker for the daemon, a Bitcoin backend reading your
own node, and input bridges. Upstream files are only touched with small `cfg(target_arch =
"wasm32")` shims (listed below), so the fork can be rebased on upstream and pick up its fixes.

## How it fits together

```
Browser tab
├── liana-gui (web/app)               Liana's screens, iced on WebGL2
│   ├── compat (liana-gui/src/compat.rs)   files in localStorage, timers, downloads, file picker
│   ├── daemon/web.rs                   lianad's API, as JSON-RPC to the worker
│   ├── textbridge                      phone keyboard, copy and paste
│   └── hw::web + web/ledger            Ledger over WebUSB, through async-hwi's Ledger code
└── Web Worker (web/app/static/worker.js)
    └── lianad (web/core, wasm32-wasip1)    upstream daemon and SQLite, files saved to IndexedDB
        └── compact filters backend (web/core/src/cbf.rs)
              └── your node, same origin: node/rest/* and node/broadcast
```

| Path | What it is |
| --- | --- |
| `app/` | The app: `liana-gui` started in a browser tab (`src/main.rs`), the worker, the input bridges, the WebUSB Ledger source. `build.sh` builds everything into `app/dist`. |
| `core/` | `liana-web-core`: upstream `lianad` through its `embed` feature, as a WebAssembly module for the worker, and the compact block filters backend. |
| `ledger/` | Ledger over WebUSB: the USB transport for Ledger's own Bitcoin client (the same client desktop Liana uses through `async-hwi`). |
| `scripts/gdrive-token.js` | Server side of the Google Drive backup sign-in (nginx njs), see below. |
| `app/patches/` | Two third-party crates patched for browsers, used by the web build only: `window_clipboard` (iced's clipboard, browser backend added) and `async-hwi` (its Ledger code without the native USB parts). |
| `ui/` | The first UI spike (sample data). Superseded by `app/`. |
| `scripts/` | Build and test helpers. |
| `BACKUP.md` | Design of the automatic encrypted backup to Google Drive and iCloud. |

## Your node

The wallet reads the chain from your own Bitcoin Core node, served under `node/` next to the app
(same origin, so no CORS and no credentials in the browser):

| Path | Served by |
| --- | --- |
| `node/rest/...` | Bitcoin Core's REST interface, proxied as is. The node needs `rest=1` and `blockfilterindex=1`. Used: `chaininfo.json`, `blockhashbyheight/<h>.bin`, `headers/<hash>.bin?count=<n>`, `blockfilter/basic/<hash>.bin`, `block/<hash>.bin`, `tx/<txid>.bin`. Only `GET`. |
| `POST node/broadcast` | A small proxy that passes the body (raw transaction hex) to `sendrawtransaction` and answers 200 with the txid, or an error status with bitcoind's message. Keeps RPC credentials on the server. |

Block filters are fetched ahead in batches of 144 (about a day of blocks), 8 at a time, so that
opening a wallet after days away, and rescans, don't wait for one round trip to the node per block
(`liana_host.prefetch` in `core/src/http.rs`, `fetchAhead` in `app/static/worker.js`). A server
that limits requests per visitor should allow bursts of a few hundred `node/rest` requests; on a
429 the worker waits and tries again.

A new wallet starts watching at the node's tip. Past transactions of an imported wallet are found
with Settings > Node > Blockchain rescan, like with upstream's bitcoind backend. Limits of this
first version: incoming payments show once confirmed (the wallet's own transactions show right
away), and there's no mempool data for fee bumping (the node rejects a replacement whose fee is
too low).

## Network

`<meta name="liana-network">` in `app/index.html` sets the network the app opens on; it must match
the node. `build.sh` writes it from `LIANA_NETWORK` (`bitcoin`, `signet`, `testnet`, `testnet4`,
`regtest`; default `signet`).

## Phones: keyboard, copy and paste

iced draws Liana's screens on a canvas, and its browser backend has no on-screen keyboard or
clipboard support. `app/src/textbridge.rs` tells `app/static/textbridge.js` where the text fields
are; a tap on one focuses a hidden textarea, which brings up the phone's keyboard, and what is typed
or pasted there is forwarded to the canvas as key presses. Copy buttons write to the system
clipboard. On narrow screens the app is drawn at down to 75% size so that Liana's desktop layouts
fit.

## Files

Exports (backups, descriptors, PSBTs, labels) are downloaded by the browser; imports open the
browser's file picker. The wallet's own files live in the browser: the GUI's in `localStorage`,
the daemon's (including its SQLite database) in IndexedDB. Clearing the site's data deletes them,
so keep the backup (`BACKUP.md`).

## Google Drive backup

The open wallets' backups (the file of Settings > Import/export > Export wallet, made by Liana's
own code) are kept up to date in a "Liana backups" folder of the user's Google Drive, optionally
encrypted with a passphrase (PBKDF2-SHA256, 600,000 rounds, and AES-256-GCM, with the browser's
own crypto). A "Back up to Google Drive" button at the top right sets it up. To restore, Liana's
wallet import screen has a separate "Restore from Google Drive" entry next to its own "Import a
backup": it lists the backups, asks for the passphrase if needed, and then runs Liana's own import.

iCloud Drive and Proton Drive have no web API, so there the same file is saved on the friend's
tap: with the share sheet on phones and tablets (iPhone: "Save to Files", then iCloud Drive or
Proton Drive; Android: the Proton Drive app, as a `.txt` since Chrome on Android shares no `.json`),
with the save dialog on Chrome and Edge on computers (to the iCloud Drive or Proton Drive folder),
or as a download. The backup button reminds them when a wallet changed since the last save, and
the restore entry opens the file picker. No setup is needed; `LIANA_ICLOUD_BACKUP` in `build.sh`
limits it to iPhones and iPads (`ios`) or turns it off (`off`). Details in `BACKUP.md`.

- `liana-gui/src/app/cloud_backup.rs` makes the backup at most once a minute while a wallet is
  open, and hands it to the page only when it changed.
- `app/static/cloud.js` signs in, encrypts and uploads; `app/static/gdrive-callback.*` is the page
  Google sends the user back to. Only the `drive.file` scope is asked: Liana sees the files it
  created, nothing else of the Drive.
- Google sign-in uses the authorization code flow with PKCE. So that backups keep syncing without
  signing in again every hour, the server adds the OAuth client secret when the browser exchanges
  the code and refreshes its token: `POST gdrive/token` and `POST gdrive/refresh`, see
  `scripts/gdrive-token.js` (nginx njs). They keep no state and never see wallet data.

Setup, once:

1. In the Google Cloud console, create a project and enable the Google Drive API.
2. Google Auth Platform > Branding: app name and support email. Audience: External. Data access:
   add the `.../auth/drive.file` scope (non-sensitive). Publish the app ("In production"): in
   "Testing", Google ends the sign-in after 7 days and only listed test users can use it.
3. Clients > Create client > Web application. Authorized JavaScript origin: the app's origin
   (such as `https://liana.example.com`). Authorized redirect URI: the origin followed by
   `/gdrive-callback.html`. Google wants HTTPS and a host under a public top-level domain; a
   home-only name such as `liana.home.arpa` may be refused. A tailnet name
   (`<machine>.<tailnet>.ts.net`) or a name under a domain you own works, even if it only
   resolves at home.
4. Build with `LIANA_GOOGLE_CLIENT_ID=<client id>`, and give the server the client ID and secret
   (`LIANA_GOOGLE_CLIENT_ID`, `LIANA_GOOGLE_CLIENT_SECRET`) for `gdrive/token` and `gdrive/refresh`.
5. CSP: add `connect-src 'self' https://www.googleapis.com https://oauth2.googleapis.com`.

## Signing devices

- **Ledger over USB** (desktop Chrome and Edge, Chrome on Android; iPhones have no WebUSB): a
  "Connect a Ledger" button lets the browser allow the device once; then it shows in Liana's own
  signing device lists, handled by async-hwi's Ledger code like on desktop.
- **QR** (iPhone and everywhere; Coldcard Q, Jade, Keystone, Passport, SeedSigner, Krux): not built
  yet.
- **Hot keys** are disabled in browsers: the seed would sit in browser storage.

## Upstream files touched

None of these change desktop behaviour. Most are one-line swaps of `std`/`tokio` file and time
APIs for `liana_gui::compat`, which re-exports them on desktop.

- `liana`: `Cargo.toml` (web-time for browsers), `src/random.rs` (browser clock for extra
  entropy; the main entropy still comes from getrandom).
- `lianad`: `Cargo.toml` (`embed` feature, Electrum client native only), `src/embed.rs` (new:
  the daemon without threads, polled by the caller, and a JSON-RPC entry point), `src/lib.rs`,
  `src/bitcoin/mod.rs`, `src/jsonrpc/mod.rs`, `src/jsonrpc/server/mod.rs` (cfgs).
- `liana-connect`: `src/keys/http.rs` (`async_trait(?Send)` on wasm).
- `liana-gui`:
  - New: `src/compat.rs` (platform layer), `src/daemon/web.rs` (daemon client for the worker).
  - `Cargo.toml`: native-only dependencies moved under a target section; browser dependencies.
  - `src/hw.rs`: Ledger over WebUSB on wasm (`hw::web`), desktop devices native only.
  - `src/app/mod.rs` and new `src/app/cloud_backup.rs`: Google Drive backup of the open wallet.
  - `src/installer/message.rs`, `src/installer/view/mod.rs`, `src/installer/step/descriptor/mod.rs`:
    the separate restore entry ("Restore from Google Drive", "from iCloud Drive" or both, named by
    `cloud.js`), which reuses Liana's own backup import.
  - `src/export.rs`: file access through compat; `get_path` downloads and file picker on wasm.
  - `src/installer/mod.rs`, `src/launcher.rs`, `src/loader.rs`, `src/app/mod.rs`,
    `src/app/settings/mod.rs`: compat file, runtime and URL calls; no node setup on wasm.
  - Installer steps skipped on wasm: node choice (`step/backend.rs`, `step/node/*.rs`) and hot key
    recovery (`step/mnemonic.rs`); hot key entry hidden (`step/descriptor/editor/key.rs`).
  - `async_trait(?Send)` on wasm and compat `Instant`/runtime/fs in: `app/cache.rs`,
    `app/config.rs`, `app/state/export.rs`, `app/state/mod.rs`, `app/state/spend/step.rs`,
    `app/view/fiat.rs`, `app/wallet.rs`, `daemon/client/*.rs`, `daemon/embedded.rs`,
    `daemon/mod.rs`, `delete.rs`, `dir.rs`, `download.rs`, `gui/*.rs`, `installer/decrypt.rs`,
    `node/bitcoind.rs`, `services/**`, `utils/*.rs`, `lib.rs`.

Check after changes: `cargo clippy -p liana-gui --all-targets -- -D warnings`, `cargo test -p
liana-gui`, `cargo test -p lianad`, and in `web/core`, `cargo test`.

## Build

Needs: rustup targets `wasm32-unknown-unknown` and `wasm32-wasip1`, wasi-sdk 25 (`WASI_SDK`),
wasm-bindgen-cli 0.2.129, binaryen's `wasm-opt` (version 123).

```sh
export WASI_SDK=/path/to/wasi-sdk-25.0-x86_64-linux
LIANA_NETWORK=bitcoin LIANA_GOOGLE_CLIENT_ID=... web/app/build.sh   # into web/app/dist
```

Serve `dist/` with gzip or brotli for `.wasm`, and `.wasm` as `application/wasm`. With a CSP:
`script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'`, plus the Google Drive hosts above.

To try it without a node, `web/core`'s `testnode_server` serves the built app and a fake signet
node, with `POST /control/pay?address=..&sat=..` and `POST /control/mine?n=..`:

```sh
cd web/core && cargo run --bin testnode_server -- ../app/dist 8767
```

## Deployment

A push to `master` of alexandre-k/liana deploys https://liana.packetwraith.site by itself once the
tests in `web/core` and `web/ledger` pass (`.github/workflows/deploy-web.yml`). It needs the
repository secret `GITOPS_REPO_TOKEN`: a fine-grained token on homelab-gitops with Contents read
and write. The image itself is built in homelab-gitops (`services/liana-web`).

## Tests

```sh
cd web/core && cargo test            # compact filters backend driving the upstream daemon
cd web/ledger && cargo test          # USB framing and wallet policy
# cloud.js (Google Drive and iCloud Drive backup dialogs), in jsdom: needs `npm install jsdom fake-indexeddb`
node web/scripts/test-cloud.mjs web/app/static/cloud.js
node web/scripts/test-reactor.mjs web/app/dist/liana_web_core.wasm /tmp/d http://127.0.0.1:8767
```

Rendering note: iced needs its `wgpu` feature to draw on the GPU (WebGL2); with only `webgl` it
falls back to a slow software renderer. Playwright's phone emulation reports a wrong
`devicePixelContentBoxSize`, which makes the UI look scaled up; test with `deviceScaleFactor` and
a plain viewport, or on a real device.
