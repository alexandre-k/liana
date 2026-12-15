// Drive the core reactor module (web/core, built for wasm32-wasip1) like the Web Worker does,
// under Node's WASI, against a node at <node url> (such as web/core's testnode_server, whose
// /control endpoints this script uses to pay the wallet and mine).
// Usage: node test-reactor.mjs <liana_web_core.wasm> <host dir> <server url>
import { readFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { WASI } from "node:wasi";
import { argv } from "node:process";

const [wasmPath, hostDir, server] = argv.slice(2);

// liana_host.http, made synchronous with curl (the worker uses a synchronous XMLHttpRequest).
function hostHttp(ptr, len) {
  const req = JSON.parse(new TextDecoder().decode(new Uint8Array(ex.memory.buffer, ptr, len)));
  const args = ["-s", "-o", "-", "-w", "%{http_code}", "-X", req.method, `${server}/node/${req.path}`];
  if (req.body) args.push("--data-binary", Buffer.from(req.body, "hex").toString("latin1"));
  let out = execFileSync("curl", args);
  const status = Number(out.subarray(out.length - 3).toString());
  const body = out.subarray(0, out.length - 3);
  const outPtr = ex.liana_alloc(body.length + 2);
  const view = new Uint8Array(ex.memory.buffer, outPtr, body.length + 2);
  view[0] = status & 0xff;
  view[1] = status >> 8;
  view.set(body, 2);
  return (BigInt(outPtr) << 32n) | BigInt(body.length + 2);
}
const control = (cmd) => execFileSync("curl", ["-s", "-X", "POST", `${server}/control/${cmd}`]).toString();
const wasi = new WASI({ version: "preview1", args: [], env: {}, preopens: { "/data": hostDir } });
const module = await WebAssembly.compile(await readFile(wasmPath));
const instance = await WebAssembly.instantiate(module, {
  ...wasi.getImportObject(),
  // No fetching ahead: every request is made when the daemon asks.
  liana_host: { http: hostHttp, prefetch: () => 0 },
});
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
const pollAll = () => {
  for (;;) {
    const res = call(3, "");
    if (res.err || !JSON.parse(res.ok).more) return res;
  }
};
console.log("poll", JSON.stringify(pollAll()));
console.log("getinfo", JSON.stringify(rpc("getinfo", null)).slice(0, 300));
console.log("getnewaddress", JSON.stringify(rpc("getnewaddress", null)));
console.log("bad method", JSON.stringify(rpc("nope", null)));

// Pay the new address, mine, and see the coin.
const addr = rpc("getnewaddress", null).result.address;
console.log("pay", control(`pay?address=${addr}&sat=123456`));
console.log("mine", control("mine?n=2"));
console.log("poll", JSON.stringify(pollAll()));
const coins = rpc("listcoins", [[], []]).result.coins;
console.log("coins", JSON.stringify(coins.map((c) => [c.amount, c.block_height])));
if (coins.length !== 1 || coins[0].amount !== 123456) throw new Error("coin not found");
console.log("getinfo", JSON.stringify(rpc("getinfo", null)).slice(0, 120));
console.log("OK");
