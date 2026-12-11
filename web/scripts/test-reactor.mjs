// Drive the core reactor module (web/core, built for wasm32-wasip1) like the Web Worker does,
// under Node's WASI. Usage: node test-reactor.mjs <liana_web_core.wasm> <host dir>
import { readFile } from "node:fs/promises";
import { WASI } from "node:wasi";
import { argv } from "node:process";

const [wasmPath, hostDir] = argv.slice(2);
const wasi = new WASI({ version: "preview1", args: [], env: {}, preopens: { "/data": hostDir } });
const module = await WebAssembly.compile(await readFile(wasmPath));
const instance = await WebAssembly.instantiate(module, wasi.getImportObject());
wasi.initialize(instance);
const ex = instance.exports;

function call(kind, body) {
  const bytes = new TextEncoder().encode(body);
  const ptr = ex.liana_alloc(bytes.length);
  new Uint8Array(ex.memory.buffer, ptr, bytes.length).set(bytes);
  const packed = ex.liana_call(kind, ptr, bytes.length);
  const outPtr = Number(packed >> 32n), outLen = Number(packed & 0xffffffffn);
  const out = new TextDecoder().decode(new Uint8Array(ex.memory.buffer, outPtr, outLen));
  ex.liana_free(outPtr, outLen);
  return JSON.parse(out);
}

const desc = "wsh(or_d(pk([f5acc2fd]tpubD6NzVbkrYhZ4YgUx2ZLNt2rLYAMTdYysCRzKoLu2BeSHKvzqPaBDvf17GeBPnExUVPkuBpx4kniP964e2MxyzzazcXLptxLXModSVCVEV1T/<0;1>/*),and_v(v:pkh([8a64f2a9]tpubD6NzVbkrYhZ4WmzFjvQrp7sDa4ECUxTi9oby8K4FZkd3XCBtEdKwUiQyYJaxiJo5y42gyDWEczrFpozEjeLxMPxjf2WtkfcbpUdfvNnozWF/<0;1>/*),older(10))))#d72le4dr";
const toml = `data_dir = "/data/w1"\nlog_level = "info"\nmain_descriptor = "${desc}"\n\n[bitcoin_config]\nnetwork = "signet"\npoll_interval_secs = 30\n`;
const rpc = (method, params) => JSON.parse(call(2, JSON.stringify({ jsonrpc: "2.0", id: 1, method, params })).ok);

console.log("start", JSON.stringify(call(0, toml)));
console.log("poll", JSON.stringify(call(3, "")));
console.log("getinfo", JSON.stringify(rpc("getinfo", null)).slice(0, 300));
console.log("getnewaddress", JSON.stringify(rpc("getnewaddress", null)));
console.log("bad method", JSON.stringify(rpc("nope", null)));
