// Web Worker running the Liana daemon: upstream lianad, built for wasm32-wasip1 (web/core),
// on an in-memory WASI file system that is saved to IndexedDB after every change.
//
// Messages from the page: { id, kind, body } with kind 0 = start (daemon.toml), 1 = stop,
// 2 = JSON-RPC request. Answers: { id, ok } or { id, err }.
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
  const module = await WebAssembly.compileStreaming(fetch("./liana_web_core.wasm"));
  const instance = await WebAssembly.instantiate(module, {
    wasi_snapshot_preview1: wasi.wasiImport,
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

async function poll() {
  try {
    const res = call(CALL_POLL, "");
    if (res.err) console.warn("[lianad] poll:", res.err);
    await saveFiles(db, root);
  } catch (e) {
    console.error("[lianad] poll failed", e);
  }
}

const ready = init();

self.onmessage = async (event) => {
  const { id, kind, body } = event.data;
  try {
    await ready;
    const res = call(kind, body);
    if (kind === CALL_START && res.ok !== undefined) {
      clearInterval(pollTimer);
      pollTimer = setInterval(poll, POLL_INTERVAL_MS);
      await poll();
    } else if (kind === CALL_STOP) {
      clearInterval(pollTimer);
    }
    await saveFiles(db, root);
    // A broadcast asks for an immediate poll, like the desktop daemon does.
    if (kind === CALL_RPC && body.includes('"broadcastspend"')) setTimeout(poll, 0);
    self.postMessage({ id, ...res });
  } catch (e) {
    self.postMessage({ id, err: String(e && e.stack ? e.stack : e) });
  }
};
