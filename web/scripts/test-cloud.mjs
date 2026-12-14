// Test of web/app/static/cloud.js in jsdom: the iCloud Drive and Proton Drive backup file (share
// sheet on iPhone and Android, save dialog on computers, change reminder, restore with and without
// a passphrase) and which drives are offered.
// Needs: npm install jsdom fake-indexeddb. Run: node web/scripts/test-cloud.mjs web/app/static/cloud.js
import { JSDOM } from "jsdom";
import "fake-indexeddb/auto";
import fs from "node:fs";
import assert from "node:assert/strict";

const src = fs.readFileSync(process.argv[2], "utf8");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";
const ANDROID = "Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Mobile Safari/537.36";

function page({ clientId = "", icloud = "", share = true, ua, touch = 0, shareTypes }) {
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
  if (ua) Object.defineProperty(w.navigator, "userAgent", { value: ua });
  Object.defineProperty(w.navigator, "maxTouchPoints", { value: ua || touch ? 5 : 0 });
  const shared = [];
  if (share) {
    w.navigator.canShare = ({ files }) =>
      files.every((f) => f instanceof w.File && (!shareTypes || shareTypes.includes(f.type)));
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

// 2. iPhone, without Google Drive: setup, encrypted save, change detection, restore.
{
  const { w, doc, shared } = page({ ua: IPHONE });
  const c = w.lianaCloud;
  assert.equal(c.available(), true);
  assert.equal(c.restoreLabel(), "Restore from iCloud or Proton Drive");
  c.backupChanged("abc123-1700000000", "⁨Vault⁩", "signet", backup(1));
  await sleep(50);
  assert.equal(label(doc), "Back up to iCloud or Proton");
  doc.querySelector(".lc-btn").click();
  assert.match(dialogText(doc), /Back up to iCloud or Proton Drive/);
  const [p1, p2] = doc.querySelectorAll(".lc-box input[type=password]");
  p1.value = p2.value = "correct horse battery";
  btn(doc, "Continue").click();
  await until(() => btn(doc, "Save to Files") && !btn(doc, "Save to Files").disabled, "save button");
  btn(doc, "Save to Files").click();
  await until(() => shared.length === 1 && !doc.querySelector(".lc-box"), "shared");
  assert.equal(shared[0].name, "Liana - Vault (signet).encrypted.json");
  const env = JSON.parse(new TextDecoder().decode(await shared[0].arrayBuffer()));
  assert.equal(env.format, "liana-web-encrypted-backup");
  assert.ok(!(new TextDecoder().decode(await shared[0].arrayBuffer())).includes("wsh("), "descriptor not in clear");
  assert.equal(label(doc), "Backup: saved");
  console.log("ok: encrypted save through the share sheet");

  // Same content, new date (next session): nothing to save.
  c.backupChanged("abc123-1700000000", "Vault", "signet", backup(2));
  await sleep(50);
  assert.equal(label(doc), "Backup: saved");
  // A label changed: save needed.
  c.backupChanged("abc123-1700000000", "Vault", "signet", backup(3, { a: "rent" }));
  await sleep(50);
  assert.equal(label(doc), "Backup: save needed");
  doc.querySelector(".lc-btn").click();
  assert.match(dialogText(doc), /Vault changed since the last save/);
  btn(doc, "Save the backup").click();
  await until(() => btn(doc, "Save to Files") && !btn(doc, "Save to Files").disabled, "save again");
  btn(doc, "Save to Files").click();
  await until(() => shared.length === 2, "second share");
  await sleep(20);
  assert.equal(label(doc), "Backup: saved");
  console.log("ok: change detection and reminder");

  // Cancelled share sheet: not marked saved.
  w.navigator.share = async () => { const e = new Error("cancelled"); e.name = "AbortError"; throw e; };
  c.backupChanged("abc123-1700000000", "Vault", "signet", backup(4, { a: "rent", b: "food" }));
  await sleep(50);
  doc.querySelector(".lc-btn").click();
  btn(doc, "Save the backup").click();
  await until(() => btn(doc, "Save to Files") && !btn(doc, "Save to Files").disabled, "save 3");
  btn(doc, "Save to Files").click();
  await sleep(50);
  assert.ok(doc.querySelector(".lc-box"), "dialog stays open");
  assert.equal(label(doc), "Backup: save needed");
  btn(doc, "Cancel").click();
  console.log("ok: cancelled share sheet keeps the reminder");

  // Restore the saved file.
  const picked = c.pick();
  assert.match(dialogText(doc), /Restore from iCloud or Proton Drive/);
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
  assert.equal(label(doc), "Backup: saved");
  const picked = w.lianaCloud.pick();
  const input = doc.querySelector(".lc-box input[type=file]");
  const f = new w.File([backup(1)], "Liana - Spending (bitcoin).json");
  Object.defineProperty(input, "files", { value: [f], configurable: true });
  input.dispatchEvent(new w.Event("change"));
  const r = await picked;
  assert.equal(new TextDecoder().decode(r.bytes), backup(1));
  console.log("ok: download fallback and plain restore");
}

// 3b. Android: Chrome shares no .json, so the file goes as a .txt, and restores as a backup.
{
  const { w, doc, shared } = page({ ua: ANDROID, shareTypes: ["text/plain"] });
  w.lianaCloud.backupChanged("aaa-1", "Phone", "signet", backup(1));
  await sleep(50);
  doc.querySelector(".lc-btn").click();
  assert.match(dialogText(doc), /Proton Drive app/);
  doc.querySelector(".lc-box input[type=checkbox]").click(); // no encryption
  btn(doc, "Continue").click();
  await until(() => btn(doc, "Share to a drive") && !btn(doc, "Share to a drive").disabled, "share button");
  btn(doc, "Share to a drive").click();
  await until(() => shared.length === 1, "shared");
  assert.equal(shared[0].name, "Liana - Phone (signet).txt");
  await sleep(20);
  assert.equal(label(doc), "Backup: saved");
  const picked = w.lianaCloud.pick();
  const input = doc.querySelector(".lc-box input[type=file]");
  Object.defineProperty(input, "files", { value: [shared[0]], configurable: true });
  input.dispatchEvent(new w.Event("change"));
  const r = await picked;
  assert.equal(new TextDecoder().decode(r.bytes), backup(1));
  console.log("ok: Android share sheet as .txt (Proton Drive app)");
}

// 3c. Computer with a save dialog (Chrome, Edge): to the iCloud Drive or Proton Drive folder.
{
  const { w, doc, shared } = page({});
  const written = [];
  w.showSaveFilePicker = async ({ suggestedName }) => ({
    createWritable: async () => ({ write: async (f) => written.push([suggestedName, f]), close: async () => {} }),
  });
  w.lianaCloud.backupChanged("bbb-1", "Desk", "signet", backup(1));
  await sleep(50);
  doc.querySelector(".lc-btn").click();
  assert.match(dialogText(doc), /iCloud Drive or Proton Drive folder/);
  doc.querySelector(".lc-box input[type=checkbox]").click();
  btn(doc, "Continue").click();
  await until(() => btn(doc, "Save…") && !btn(doc, "Save…").disabled, "save dialog button");
  btn(doc, "Save…").click();
  await until(() => written.length === 1 && !doc.querySelector(".lc-box"), "written");
  assert.equal(written[0][0], "Liana - Desk (signet).json");
  assert.equal(shared.length, 0, "no share sheet on a computer");
  assert.equal(label(doc), "Backup: saved");
  console.log("ok: save dialog on computers");
}

// 4. Both drives.
{
  const { w, doc } = page({ clientId: "123.apps.googleusercontent.com" });
  assert.equal(w.lianaCloud.restoreLabel(), "Restore from Google, iCloud or Proton Drive");
  assert.equal(label(doc), "Back up wallets");
  doc.querySelector(".lc-btn").click();
  assert.match(dialogText(doc), /Google Drive/);
  assert.match(dialogText(doc), /iCloud or Proton Drive/);
  [...doc.querySelectorAll(".lc-list button")].find((b) => b.textContent.startsWith("iCloud")).click();
  assert.match(dialogText(doc), /Back up to iCloud or Proton Drive/);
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
