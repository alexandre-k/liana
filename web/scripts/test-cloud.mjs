// Test of web/app/static/cloud.js in jsdom: the backup file (iCloud Drive, Proton Drive...) (share sheet save, change
// reminder, restore with and without a passphrase) and which drives are offered.
// Needs: npm install jsdom fake-indexeddb. Run: node web/scripts/test-cloud.mjs web/app/static/cloud.js
import { JSDOM } from "jsdom";
import "fake-indexeddb/auto";
import fs from "node:fs";
import assert from "node:assert/strict";

const src = fs.readFileSync(process.argv[2], "utf8");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function page({ clientId = "", icloud = "on", share = true }) {
  const dom = new JSDOM(
    `<!DOCTYPE html><html><head><meta name="liana-google-client-id" content="${clientId}"><meta name="liana-icloud-backup" content="${icloud}"></head><body></body></html>`,
    { url: "https://liana.example/", runScripts: "outside-only" },
  );
  const w = dom.window;
  Object.defineProperty(w, "crypto", { value: globalThis.crypto });
  w.TextEncoder = TextEncoder;
  w.TextDecoder = TextDecoder;
  w.indexedDB = globalThis.indexedDB;
  w.BroadcastChannel = BroadcastChannel;
  if (!w.Blob.prototype.arrayBuffer) {
    w.Blob.prototype.arrayBuffer = function () {
      return new Promise((res) => { const r = new w.FileReader(); r.onload = () => res(r.result); r.readAsArrayBuffer(this); });
    };
  }
  const shared = [];
  if (share) {
    w.navigator.canShare = ({ files }) => files.every((f) => f instanceof w.File);
    w.navigator.share = async ({ files }) => { shared.push(...files); };
  }
  w.eval(src);
  return { w, shared, doc: w.document };
}
const label = (doc) => doc.querySelector(".lc-label")?.textContent;
const dialogText = (doc) => doc.querySelector(".lc-box")?.textContent || "";
const btn = (doc, text) => [...doc.querySelectorAll(".lc-box button")].find((b) => b.textContent.startsWith(text));
async function until(f, what) { for (let i = 0; i < 200; i++) { if (f()) return; await sleep(25); } throw new Error(`timeout: ${what}`); }

const backup = (date, labels = {}) => JSON.stringify({ name: "Vault", accounts: [{ descriptor: "wsh(...)" }], network: "signet", date, proprietary: { labels } }, null, 2);

// 1. Neither drive.
{
  const { w, doc } = page({ icloud: "off" });
  assert.equal(w.lianaCloud.available(), false);
  assert.equal(doc.querySelector(".lc-btn"), null);
  console.log("ok: no drive, no backup");
}

// 2. iCloud only: setup, encrypted save, change detection, restore.
{
  const { w, doc, shared } = page({});
  const c = w.lianaCloud;
  assert.equal(c.available(), true);
  assert.equal(c.restoreLabel(), "Restore from a backup file");
  c.backupChanged("abc123-1700000000", "⁨Vault⁩", "signet", backup(1));
  await sleep(50);
  assert.equal(label(doc), "Save backup");
  doc.querySelector(".lc-btn").click();
  assert.match(dialogText(doc), /Save a backup file/);
  const [p1, p2] = doc.querySelectorAll(".lc-box input[type=password]");
  p1.value = p2.value = "correct horse battery";
  btn(doc, "Continue").click();
  await until(() => btn(doc, "Save backup file") && !btn(doc, "Save backup file").disabled, "save button");
  btn(doc, "Save backup file").click();
  await until(() => shared.length === 1 && !doc.querySelector(".lc-box"), "shared");
  assert.equal(shared[0].name, "Liana - Vault (signet).encrypted.json");
  const env = JSON.parse(new TextDecoder().decode(await shared[0].arrayBuffer()));
  assert.equal(env.format, "liana-web-encrypted-backup");
  assert.ok(!(new TextDecoder().decode(await shared[0].arrayBuffer())).includes("wsh("), "descriptor not in clear");
  assert.equal(label(doc), "Backup file: saved");
  console.log("ok: encrypted save through the share sheet");

  // Same content, new date (next session): nothing to save.
  c.backupChanged("abc123-1700000000", "Vault", "signet", backup(2));
  await sleep(50);
  assert.equal(label(doc), "Backup file: saved");
  // A label changed: save needed.
  c.backupChanged("abc123-1700000000", "Vault", "signet", backup(3, { a: "rent" }));
  await sleep(50);
  assert.equal(label(doc), "Backup file: save needed");
  doc.querySelector(".lc-btn").click();
  assert.match(dialogText(doc), /Vault changed since the last save/);
  btn(doc, "Save backup file").click();
  await until(() => btn(doc, "Save backup file") && !btn(doc, "Save backup file").disabled, "save again");
  btn(doc, "Save backup file").click();
  await until(() => shared.length === 2, "second share");
  await sleep(20);
  assert.equal(label(doc), "Backup file: saved");
  console.log("ok: change detection and reminder");

  // Cancelled share sheet: not marked saved.
  w.navigator.share = async () => { const e = new Error("cancelled"); e.name = "AbortError"; throw e; };
  c.backupChanged("abc123-1700000000", "Vault", "signet", backup(4, { a: "rent", b: "food" }));
  await sleep(50);
  doc.querySelector(".lc-btn").click();
  btn(doc, "Save backup file").click();
  await until(() => btn(doc, "Save backup file") && !btn(doc, "Save backup file").disabled, "save 3");
  btn(doc, "Save backup file").click();
  await sleep(50);
  assert.ok(doc.querySelector(".lc-box"), "dialog stays open");
  assert.equal(label(doc), "Backup file: save needed");
  btn(doc, "Cancel").click();
  console.log("ok: cancelled share sheet keeps the reminder");

  // Restore the saved file.
  const picked = c.pick();
  assert.match(dialogText(doc), /Restore from a backup file/);
  const input = doc.querySelector(".lc-box input[type=file]");
  Object.defineProperty(input, "files", { value: [shared[1]], configurable: true });
  input.dispatchEvent(new w.Event("change"));
  await until(() => /Encrypted backup/.test(dialogText(doc)), "passphrase dialog");
  doc.querySelector(".lc-box input[type=password]").value = "wrong passphrase";
  btn(doc, "Decrypt").click();
  await until(() => /Wrong passphrase/.test(dialogText(doc)), "wrong passphrase");
  doc.querySelector(".lc-box input[type=password]").value = "correct horse battery";
  btn(doc, "Decrypt").click();
  const r = await picked;
  assert.equal(r.name, "Liana - Vault (signet).json");
  assert.equal(new TextDecoder().decode(r.bytes), backup(3, { a: "rent" }));
  console.log("ok: restore and decrypt");
}

// 3. Plain file, no share sheet: download fallback; unencrypted restore.
{
  const { w, doc } = page({ share: false });
  const downloads = [];
  w.HTMLAnchorElement.prototype.click = function () { downloads.push(this.download); };
  w.URL.createObjectURL = () => "blob:x";
  w.URL.revokeObjectURL = () => {};
  w.lianaCloud.backupChanged("def456-1", "Spending", "bitcoin", backup(1));
  await sleep(50);
  doc.querySelector(".lc-btn").click();
  doc.querySelector(".lc-box input[type=checkbox]").click(); // no encryption
  btn(doc, "Continue").click();
  await until(() => btn(doc, "Download") && !btn(doc, "Download").disabled, "download button");
  btn(doc, "Download").click();
  assert.deepEqual(downloads, ["Liana - Spending (bitcoin).json"]);
  await sleep(20);
  assert.equal(label(doc), "Backup file: saved");
  const picked = w.lianaCloud.pick();
  const input = doc.querySelector(".lc-box input[type=file]");
  const f = new w.File([backup(1)], "Liana - Spending (bitcoin).json");
  Object.defineProperty(input, "files", { value: [f], configurable: true });
  input.dispatchEvent(new w.Event("change"));
  const r = await picked;
  assert.equal(new TextDecoder().decode(r.bytes), backup(1));
  console.log("ok: download fallback and plain restore");
}

// 4. Both drives.
{
  const { w, doc } = page({ clientId: "123.apps.googleusercontent.com" });
  assert.equal(w.lianaCloud.restoreLabel(), "Restore from Google Drive or a backup file");
  assert.equal(label(doc), "Back up wallets");
  doc.querySelector(".lc-btn").click();
  assert.match(dialogText(doc), /Google Drive/);
  assert.match(dialogText(doc), /Backup file/);
  [...doc.querySelectorAll(".lc-list button")].find((b) => b.textContent.startsWith("Backup file")).click();
  assert.match(dialogText(doc), /Save a backup file/);
  btn(doc, "Cancel").click();
  const picked = w.lianaCloud.pick();
  assert.match(dialogText(doc), /Restore a wallet/);
  btn(doc, "Cancel").click();
  assert.equal(await picked, null);
  console.log("ok: both drives");
}

// 5. Google Drive only: unchanged labels.
{
  const { w, doc } = page({ clientId: "123.apps.googleusercontent.com", icloud: "off" });
  assert.equal(w.lianaCloud.restoreLabel(), "Restore from Google Drive");
  assert.equal(label(doc), "Back up to Google Drive");
  doc.querySelector(".lc-btn").click();
  assert.match(dialogText(doc), /Connect Google Drive/);
  console.log("ok: Google Drive only, as before");
}
console.log("all passed");
process.exit(0);
