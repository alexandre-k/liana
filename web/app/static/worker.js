// Web Worker running the Liana daemon: upstream lianad, built for wasm32-wasip1 (web/core),
// on an in-memory WASI file system that is saved to IndexedDB after every change.
//
// Messages from the page: { id, kind, body } with kind 0 = start (daemon.toml), 1 = stop,
// 2 = JSON-RPC request. Answers: { id, ok } or { id, err }.
//
// The daemon reads the chain from the user's node, under `node/` next to the app: Bitcoin Core's
// REST interface (`node/rest/...`) and a `node/broadcast` endpoint (see web/core/src/cbf.rs).
import {
  WASI,
  File,
  OpenFile,
  ConsoleStdout,
  PreopenDirectory,
  Directory,
} from "./vendor/browser_wasi_shim/index.js";

const CALL_START = 0;
const CALL_STOP = 1;
const CALL_RPC = 2;
const CALL_POLL = 3;
const POLL_INTERVAL_MS = 30_000;
const NODE_BASE = new URL("./node/", self.location.href).href;

// --- Persistence: every file of the virtual file system, keyed by path. ---

const DB_NAME = "liana-daemon";
const STORE = "files";

function openDb() {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(DB_NAME, 1);
    req.onupgradeneeded = () => req.result.createObjectStore(STORE);
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

async function loadFiles(db) {
  return new Promise((resolve, reject) => {
    const files = new Map();
    const req = db.transaction(STORE).objectStore(STORE).openCursor();
    req.onsuccess = () => {
      const cursor = req.result;
      if (cursor) {
        files.set(cursor.key, cursor.value);
        cursor.continue();
      } else {
        resolve(files);
      }
    };
    req.onerror = () => reject(req.error);
  });
}

function walk(dir, prefix, out) {
  for (const [name, entry] of dir.contents) {
    const path = `${prefix}/${name}`;
    if (entry instanceof Directory) walk(entry, path, out);
    else out.set(path, entry);
  }
  return out;
}

const saved = new Map(); // path -> Uint8Array last saved

async function saveFiles(db, root) {
  const files = walk(root, "", new Map());
  const tx = db.transaction(STORE, "readwrite");
  const store = tx.objectStore(STORE);
  for (const [path, file] of files) {
    if (saved.get(path) !== file.data) {
      store.put(file.data, path);
      saved.set(path, file.data);
    }
  }
  for (const path of [...saved.keys()]) {
    if (!files.has(path)) {
      store.delete(path);
      saved.delete(path);
    }
  }
  return new Promise((resolve, reject) => {
    tx.oncomplete = resolve;
    tx.onerror = () => reject(tx.error);
  });
}

function buildTree(files) {
  const root = new Directory(new Map());
  for (const [path, data] of files) {
    const parts = path.split("/").filter(Boolean);
    let dir = root;
    for (const part of parts.slice(0, -1)) {
      let next = dir.contents.get(part);
      if (!next) {
        next = new Directory(new Map());
        dir.contents.set(part, next);
      }
      dir = next;
    }
    const file = new File(data);
    dir.contents.set(parts[parts.length - 1], file);
    saved.set(path, file.data);
  }
  return root;
}

// --- Requests to the node, made synchronously for the daemon (allowed in workers). ---

function hexToBytes(hex) {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.substr(i * 2, 2), 16);
  return out;
}

// --- Block filters fetched ahead, in parallel (liana_host.prefetch). ---
//
// Scanning asks for one block filter at a time, synchronously. Before a batch of blocks, the
// daemon instead lists their filters and returns; the worker fetches them in parallel, then calls
// the daemon again, which finds them here. Catching up after days away, and rescans, then take a
// few requests' time per batch instead of one round trip to the node per block.

const PREFETCH_CONCURRENCY = 8;
const prefetchQueue = [];
const prefetched = new Map(); // path -> { status, body }, until the daemon asks for it

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// liana_host.prefetch: a JSON array of GET paths at (ptr, len). Returns how many will be fetched.
function hostPrefetch(ptr, len) {
  const paths = JSON.parse(
    new TextDecoder().decode(new Uint8Array(exports_.memory.buffer, ptr, len)),
  );
  // Leftovers of a reorganization or a stopped rescan.
  if (prefetched.size > 1000) prefetched.clear();
  for (const path of paths) {
    if (!prefetched.has(path) && !prefetchQueue.includes(path)) prefetchQueue.push(path);
  }
  return prefetchQueue.length;
}

async function fetchAhead() {
  const fetcher = async () => {
    while (prefetchQueue.length) {
      const path = prefetchQueue.shift();
      // The server limits requests per visitor: on 429, wait and try again. Any other failure is
      // left to the daemon, which then asks for that path itself.
      for (let attempt = 1; attempt <= 5; attempt++) {
        try {
          const res = await fetch(NODE_BASE + path);
          if (res.status === 429) {
            await sleep(500 * attempt);
            continue;
          }
          if (res.ok) {
            prefetched.set(path, { status: res.status, body: new Uint8Array(await res.arrayBuffer()) });
          }
        } catch (e) {
          // Network error: see above.
        }
        break;
      }
    }
  };
  await Promise.all(Array.from({ length: PREFETCH_CONCURRENCY }, fetcher));
}

// liana_host.http: the request is a JSON object at (ptr, len). The answer, allocated in the
// module's memory, is the status as a little-endian u16 then the body; status 0 is a network
// error, described in the body.
function hostHttp(ptr, len) {
  const req = JSON.parse(
    new TextDecoder().decode(new Uint8Array(exports_.memory.buffer, ptr, len)),
  );
  let status = 0;
  let body;
  const ahead = req.method === "GET" ? prefetched.get(req.path) : undefined;
  if (ahead) {
    prefetched.delete(req.path);
    ({ status, body } = ahead);
  } else try {
    const xhr = new XMLHttpRequest();
    xhr.open(req.method, NODE_BASE + req.path, false);
    xhr.responseType = "arraybuffer";
    xhr.send(req.body ? hexToBytes(req.body) : null);
    status = xhr.status;
    body = new Uint8Array(xhr.response || new ArrayBuffer(0));
    if (status === 0) body = new TextEncoder().encode("The node can't be reached");
  } catch (e) {
    status = 0;
    body = new TextEncoder().encode(`The node can't be reached: ${e}`);
  }
  const outLen = body.length + 2;
  const outPtr = exports_.liana_alloc(outLen);
  const out = new Uint8Array(exports_.memory.buffer, outPtr, outLen);
  out[0] = status & 0xff;
  out[1] = status >> 8;
  out.set(body, 2);
  return (BigInt(outPtr) << 32n) | BigInt(outLen);
}

// --- The daemon module. ---

let exports_ = null;
let root = null;
let db = null;
let pollTimer = null;

async function init() {
  db = await openDb();
  root = buildTree(await loadFiles(db));
  const preopen = new PreopenDirectory("/", new Map());
  preopen.dir = root;
  const fds = [
    new OpenFile(new File([])),
    ConsoleStdout.lineBuffered((msg) => console.log(`[lianad] ${msg}`)),
    ConsoleStdout.lineBuffered((msg) => console.warn(`[lianad] ${msg}`)),
    preopen,
  ];
  const wasi = new WASI([], [], fds, { debug: false });
  // Same build version as this script's URL (index.html), so that it never meets an old module.
  const version = new URL(self.location.href).search;
  const module = await WebAssembly.compileStreaming(fetch(`./liana_web_core.wasm${version}`));
  const instance = await WebAssembly.instantiate(module, {
    wasi_snapshot_preview1: wasi.wasiImport,
    liana_host: { http: hostHttp, prefetch: hostPrefetch },
  });
  wasi.initialize(instance);
  exports_ = instance.exports;
}

function call(kind, body) {
  const bytes = new TextEncoder().encode(body);
  const ptr = exports_.liana_alloc(bytes.length);
  new Uint8Array(exports_.memory.buffer, ptr, bytes.length).set(bytes);
  const packed = exports_.liana_call(kind, ptr, bytes.length);
  const outPtr = Number(packed >> 32n);
  const outLen = Number(packed & 0xffffffffn);
  const out = new TextDecoder().decode(
    new Uint8Array(exports_.memory.buffer, outPtr, outLen),
  );
  exports_.liana_free(outPtr, outLen);
  return JSON.parse(out);
}

// Scan new blocks and update the wallet. While there are more blocks to scan (first sync,
// rescan), poll again right away; otherwise every POLL_INTERVAL_MS.
let polling = false;
async function poll() {
  if (polling) return;
  polling = true;
  clearTimeout(pollTimer);
  let more = false;
  try {
    const res = call(CALL_POLL, "");
    if (res.err) {
      console.warn("[lianad] poll:", res.err);
    } else {
      const status = JSON.parse(res.ok);
      more = status.more;
      if (status.error) console.warn("[lianad] node:", status.error);
    }
    // Saved while the next filters download.
    await Promise.all([saveFiles(db, root), fetchAhead()]);
  } catch (e) {
    console.error("[lianad] poll failed", e);
  } finally {
    polling = false;
    if (started) pollTimer = setTimeout(poll, more ? 0 : POLL_INTERVAL_MS);
  }
}

let started = false;

const ready = init();

self.onmessage = async (event) => {
  const { id, kind, body } = event.data;
  try {
    await ready;
    const res = call(kind, body);
    if (kind === CALL_START && res.ok !== undefined) {
      started = true;
      pollTimer = setTimeout(poll, 0);
    } else if (kind === CALL_STOP) {
      started = false;
      clearTimeout(pollTimer);
      prefetchQueue.length = 0;
      prefetched.clear();
    }
    await saveFiles(db, root);
    // A broadcast asks for an immediate poll, like the desktop daemon does.
    if (kind === CALL_RPC && body.includes('"broadcastspend"')) {
      clearTimeout(pollTimer);
      pollTimer = setTimeout(poll, 0);
    }
    self.postMessage({ id, ...res });
  } catch (e) {
    self.postMessage({ id, err: String(e && e.stack ? e.stack : e) });
  }
};
