// Wallet backups kept in the user's Google Drive, iCloud Drive, Proton Drive or any other drive.
//
// Two ways, which can be used together:
// - Google Drive (when configured, see below): automatic, through Google's API.
// - A backup file saved to any drive (iCloud Drive, Proton Drive, a USB stick...). Neither iCloud
//   nor Proton Drive has a web API, so the file goes through the system's share sheet ("Save to
//   Files" on iPhone, then iCloud Drive or Proton Drive), the browser's save dialog on computers,
//   or a download. Browsers only allow this after a tap, so it isn't automatic: when a wallet
//   changes, the top right button asks to save a new copy. Restoring picks the file with the
//   browser's file picker, which shows iCloud Drive and Proton Drive on iPhone.
//
// Both keep the same file as Settings > Import/export > Export wallet, optionally encrypted.
//
// The rest of this comment is about Google Drive.
//
// The app hands over each open wallet's backup when it changes (`backupChanged`, called from
// liana-gui/src/app/cloud_backup.rs): the same file as Settings > Import/export > Export wallet.
// It is uploaded to a "Liana backups" folder of the user's Drive, optionally encrypted with a
// passphrase first. Restoring goes through the "Restore from Google Drive" entry of Liana's wallet
// import screen, which asks this bridge for a file (`pick`) and then runs Liana's own import.
//
// Google sign-in: OAuth authorization code flow with PKCE, in a popup (or a full-page redirect
// where popups don't work). The code is exchanged for tokens by the server the app is served from
// (`gdrive/token` and `gdrive/refresh`, which add the OAuth client secret), so that the backup can
// keep syncing without asking the user to sign in again each hour. The browser talks to the Drive
// API directly, and only with the `drive.file` scope: Liana sees the files it created, nothing
// else of the user's Drive.
//
// Configuration: <meta name="liana-google-client-id" content="..."> in index.html. Without it,
// there's no cloud backup and Liana's screens don't offer it.
(() => {
  const CLIENT_ID = document.querySelector("meta[name=liana-google-client-id]")?.content?.trim();
  // Without a client ID, only the backup file to any drive is offered.
  const GOOGLE = !!CLIENT_ID;

  const AUTH_URL = "https://accounts.google.com/o/oauth2/v2/auth";
  const REVOKE_URL = "https://oauth2.googleapis.com/revoke";
  const DRIVE = "https://www.googleapis.com/drive/v3";
  const UPLOAD = "https://www.googleapis.com/upload/drive/v3";
  const SCOPE = "https://www.googleapis.com/auth/drive.file";
  const FOLDER_NAME = "Liana backups";
  const FOLDER_MIME = "application/vnd.google-apps.folder";
  const REDIRECT_URI = new URL("gdrive-callback.html", location.href).href;
  const SETTINGS = "liana-gdrive";
  const CALLBACK = "liana-gdrive-callback";
  const PENDING = "liana-gdrive-pending";
  const KDF_ITERATIONS = 600000;
  const ENVELOPE = "liana-web-encrypted-backup";

  // --- Settings, kept in this browser. ---

  // { refreshToken, folderId, encrypt, salt, synced: { [walletId]: { name, at } } }
  const settings = () => JSON.parse(localStorage.getItem(SETTINGS) || "{}");
  const saveSettings = (s) => localStorage.setItem(SETTINGS, JSON.stringify(s));
  const update = (f) => {
    const s = settings();
    f(s);
    saveSettings(s);
    render();
  };
  const connected = () => GOOGLE && !!settings().refreshToken;

  // Latest backup of each wallet opened in this session, to back up on demand:
  // { name, network, json, hash } by wallet ID.
  const lastBackups = new Map();

  // --- Small helpers. ---

  const b64 = (bytes) => btoa(String.fromCharCode(...new Uint8Array(bytes)));
  const unb64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
  const b64url = (bytes) => b64(bytes).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  const random = (n) => crypto.getRandomValues(new Uint8Array(n));

  let status = { error: null, busy: false };
  const setStatus = (s) => {
    status = { ...status, ...s };
    render();
  };

  // --- Encryption: PBKDF2-SHA256 and AES-256-GCM, with the browser's own crypto. ---

  async function deriveKey(passphrase, salt, iterations = KDF_ITERATIONS) {
    const base = await crypto.subtle.importKey(
      "raw",
      new TextEncoder().encode(passphrase),
      "PBKDF2",
      false,
      ["deriveKey"],
    );
    return crypto.subtle.deriveKey(
      { name: "PBKDF2", hash: "SHA-256", salt, iterations },
      base,
      { name: "AES-GCM", length: 256 },
      false,
      ["encrypt", "decrypt"],
    );
  }

  // The key derived from the passphrase is kept (not extractable) in IndexedDB, so the backup
  // keeps syncing encrypted without asking for the passphrase again. The passphrase itself is not
  // stored.
  function keyStore(mode, f) {
    return new Promise((resolve, reject) => {
      const open = indexedDB.open("liana-cloud", 1);
      open.onupgradeneeded = () => open.result.createObjectStore("keys");
      open.onerror = () => reject(open.error);
      open.onsuccess = () => {
        const tx = open.result.transaction("keys", mode);
        const req = f(tx.objectStore("keys"));
        tx.oncomplete = () => resolve(req.result);
        tx.onerror = () => reject(tx.error);
      };
    });
  }
  // "backup": Google Drive's key, "file-backup": the backup file's.
  const storedKey = (name = "backup") => keyStore("readonly", (s) => s.get(name));
  const storeKey = (key, name = "backup") => keyStore("readwrite", (s) => s.put(key, name));
  const forgetKey = (name = "backup") => keyStore("readwrite", (s) => s.delete(name));

  async function encrypt(text) {
    const s = settings();
    const key = await storedKey();
    if (!key || !s.salt) {
      throw new Error("Set the backup passphrase: tap here, then Change encryption.");
    }
    return encryptWith(text, key, s.salt);
  }

  async function encryptWith(text, key, salt) {
    const iv = random(12);
    const data = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv },
      key,
      new TextEncoder().encode(text),
    );
    return JSON.stringify({
      format: ENVELOPE,
      version: 1,
      kdf: { name: "PBKDF2", hash: "SHA-256", iterations: KDF_ITERATIONS, salt },
      cipher: { name: "AES-GCM", iv: b64(iv) },
      data: b64(data),
    });
  }

  function envelope(bytes) {
    try {
      const e = JSON.parse(new TextDecoder().decode(bytes));
      return e && e.format === ENVELOPE ? e : null;
    } catch {
      return null;
    }
  }

  async function decrypt(env, passphrase) {
    const key = await deriveKey(passphrase, unb64(env.kdf.salt), env.kdf.iterations);
    const data = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: unb64(env.cipher.iv) },
      key,
      unb64(env.data),
    );
    return new Uint8Array(data);
  }

  // --- Google sign-in. ---

  let accessToken = null;
  let accessExpiry = 0;

  async function tokenRequest(path, body) {
    const res = await fetch(path, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    const json = await res.json().catch(() => ({}));
    if (!res.ok) {
      const err = new Error(json.error_description || json.error || `HTTP ${res.status}`);
      err.revoked = json.error === "invalid_grant";
      throw err;
    }
    return json;
  }

  async function token() {
    if (accessToken && Date.now() < accessExpiry - 60000) return accessToken;
    const { refreshToken } = settings();
    if (!refreshToken) throw new Error("Not connected to Google Drive.");
    try {
      const t = await tokenRequest("gdrive/refresh", { refresh_token: refreshToken });
      accessToken = t.access_token;
      accessExpiry = Date.now() + (t.expires_in || 3600) * 1000;
      return accessToken;
    } catch (e) {
      if (e.revoked) {
        // Revoked, or expired (in a Google project still in "Testing", after 7 days).
        update((s) => delete s.refreshToken);
        throw new Error("Google Drive access has ended: connect again.");
      }
      throw e;
    }
  }

  async function finishSignIn(cb, pending) {
    if (!cb || !pending || cb.state !== pending.state) throw new Error("Google sign-in failed.");
    if (cb.error) throw new Error(`Google sign-in: ${cb.error}`);
    const t = await tokenRequest("gdrive/token", {
      code: cb.code,
      code_verifier: pending.verifier,
      redirect_uri: REDIRECT_URI,
    });
    if (!t.refresh_token) throw new Error("Google didn't grant offline access.");
    accessToken = t.access_token;
    accessExpiry = Date.now() + (t.expires_in || 3600) * 1000;
    update((s) => (s.refreshToken = t.refresh_token));
  }

  // Must be called from a click or tap, so the browser allows the popup.
  function signIn() {
    const popup = window.open("about:blank", "liana-google-signin", "width=500,height=650");
    const state = b64url(random(16));
    const verifier = b64url(random(48));
    const pending = { state, verifier, mode: popup ? "popup" : "redirect" };
    localStorage.setItem(PENDING, JSON.stringify(pending));
    localStorage.removeItem(CALLBACK);
    return crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier)).then((hash) => {
      const url = `${AUTH_URL}?${new URLSearchParams({
        client_id: CLIENT_ID,
        redirect_uri: REDIRECT_URI,
        response_type: "code",
        scope: SCOPE,
        code_challenge: b64url(hash),
        code_challenge_method: "S256",
        state,
        access_type: "offline",
        prompt: "consent",
      })}`;
      if (!popup) {
        // No popups here (some home screen apps): sign in in this page; it comes back to the
        // app, which then finishes (see the end of this file).
        location.assign(url);
        return new Promise(() => {});
      }
      popup.location = url;
      return new Promise((resolve, reject) => {
        const channel = new BroadcastChannel(CALLBACK);
        let finished = false;
        const done = (cb) => {
          if (finished) return;
          finished = true;
          channel.close();
          window.removeEventListener("storage", onStorage);
          localStorage.removeItem(CALLBACK);
          localStorage.removeItem(PENDING);
          finishSignIn(cb, pending).then(resolve, reject);
        };
        const onStorage = (e) => {
          if (e.key === CALLBACK && e.newValue) done(JSON.parse(e.newValue));
        };
        channel.onmessage = (e) => done(e.data);
        window.addEventListener("storage", onStorage);
        signInCancel = () => {
          channel.close();
          window.removeEventListener("storage", onStorage);
          reject(new Error("Sign-in cancelled."));
        };
      });
    });
  }
  let signInCancel = null;

  async function disconnect() {
    const { refreshToken } = settings();
    if (refreshToken) {
      fetch(`${REVOKE_URL}?token=${encodeURIComponent(refreshToken)}`, { method: "POST" }).catch(
        () => {},
      );
    }
    accessToken = null;
    await forgetKey().catch(() => {});
    update((s) => {
      delete s.refreshToken;
      delete s.folderId;
      delete s.encrypt;
      delete s.salt;
      s.synced = {};
    });
  }

  // --- Drive. ---

  async function drive(url, init = {}) {
    const res = await fetch(url, {
      ...init,
      headers: { ...(init.headers || {}), Authorization: `Bearer ${await token()}` },
    });
    if (res.status === 401) accessToken = null;
    if (!res.ok) {
      const body = await res.json().catch(() => ({}));
      throw new Error(body.error?.message || `Google Drive: HTTP ${res.status}`);
    }
    return res;
  }

  const query = (q, fields) =>
    drive(`${DRIVE}/files?${new URLSearchParams({ q, fields, spaces: "drive", orderBy: "modifiedTime desc" })}`)
      .then((r) => r.json())
      .then((r) => r.files || []);

  async function folder() {
    const s = settings();
    if (s.folderId) {
      const f = await drive(`${DRIVE}/files/${s.folderId}?fields=id,trashed`)
        .then((r) => r.json())
        .catch(() => null);
      if (f && !f.trashed) return f.id;
    }
    const [existing] = await query(
      `name = '${FOLDER_NAME}' and mimeType = '${FOLDER_MIME}' and trashed = false`,
      "files(id)",
    );
    const id =
      existing?.id ??
      (
        await drive(`${DRIVE}/files?fields=id`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ name: FOLDER_NAME, mimeType: FOLDER_MIME }),
        }).then((r) => r.json())
      ).id;
    update((s) => (s.folderId = id));
    return id;
  }

  function multipart(metadata, content) {
    const boundary = `liana${b64url(random(12))}`;
    const body = new Blob([
      `--${boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n`,
      JSON.stringify(metadata),
      `\r\n--${boundary}\r\nContent-Type: application/json\r\n\r\n`,
      content,
      `\r\n--${boundary}--`,
    ]);
    return { body, headers: { "Content-Type": `multipart/related; boundary=${boundary}` } };
  }

  async function upload(walletId, name, network, json) {
    // One file per descriptor and network, whichever device or install backs it up (the
    // wallet ID also holds the time the wallet was added to this install).
    const key = `${walletId.split("-")[0].replace(/[^a-z0-9]/gi, "")}-${network}`;
    const s = settings();
    const content = s.encrypt ? await encrypt(json) : json;
    // Without the invisible direction marks Liana's translations put around names.
    const safe = name.replace(/[\u2066-\u2069]/g, "").replace(/[\\/:*?"<>|]/g, "_");
    const fileName = `Liana - ${safe} (${network})${s.encrypt ? ".encrypted" : ""}.json`;
    const parent = await folder();
    const [existing] = await query(
      `appProperties has { key='lianaWallet' and value='${key}' } and trashed = false`,
      "files(id)",
    );
    if (existing) {
      // Same file, new revision: Drive keeps the earlier ones in the file's version history.
      const { body, headers } = multipart({ name: fileName }, content);
      await drive(`${UPLOAD}/files/${existing.id}?uploadType=multipart&fields=id`, {
        method: "PATCH",
        headers,
        body,
      });
    } else {
      const { body, headers } = multipart(
        {
          name: fileName,
          parents: [parent],
          mimeType: "application/json",
          appProperties: { lianaWallet: key, lianaNetwork: network },
        },
        content,
      );
      await drive(`${UPLOAD}/files?uploadType=multipart&fields=id`, { method: "POST", headers, body });
    }
    update((s) => {
      s.synced = s.synced || {};
      s.synced[walletId] = { name, network, at: Date.now() };
    });
  }

  // Latest backup of each open wallet not yet uploaded.
  const pending = new Map();
  let syncing = false;

  async function sync() {
    if (syncing || !connected()) return;
    syncing = true;
    setStatus({ busy: true });
    try {
      for (const [walletId, b] of pending) {
        await upload(walletId, b.name, b.network, b.json);
        if (pending.get(walletId) === b) pending.delete(walletId);
      }
      setStatus({ error: null });
    } catch (e) {
      console.warn("Cloud backup:", e);
      setStatus({ error: e.message });
    } finally {
      syncing = false;
      setStatus({ busy: false });
      // Backups handed over while uploading.
      if (pending.size && !status.error) setTimeout(sync, 1000);
    }
  }
  // Retry after failures (offline, server restarting...).
  setInterval(() => pending.size && sync(), 5 * 60 * 1000);

  // --- Restore. ---

  async function listBackups() {
    const parent = await folder();
    return query(
      `'${parent}' in parents and trashed = false and mimeType != '${FOLDER_MIME}'`,
      "files(id,name,modifiedTime)",
    );
  }

  async function download(id) {
    const res = await drive(`${DRIVE}/files/${id}?alt=media`);
    return new Uint8Array(await res.arrayBuffer());
  }

  // --- Interface. ---

  const style = document.createElement("style");
  style.textContent = `
    .lc-btn { position: fixed; top: 3px; right: 8px; z-index: 10; display: flex; align-items: center;
      gap: 6px; height: 24px; padding: 0 10px; border-radius: 12px; border: 1px solid #3a3a3a;
      background: #202020; color: #ccc; font: 600 12px system-ui, sans-serif; cursor: pointer; }
    .lc-dot { width: 8px; height: 8px; border-radius: 50%; background: #777; }
    .lc-back { position: fixed; inset: 0; z-index: 20; background: rgba(0,0,0,.6); display: flex;
      align-items: center; justify-content: center; padding: 16px; }
    .lc-box { width: min(440px, 100%); max-height: 90vh; overflow: auto; box-sizing: border-box;
      background: #1c1c1c; color: #eee; border: 1px solid #333; border-radius: 16px; padding: 22px;
      font: 14px/1.45 system-ui, sans-serif; }
    .lc-box h2 { font-size: 18px; margin: 0 0 10px; }
    .lc-box p { margin: 8px 0; color: #bbb; }
    .lc-box .lc-warn { color: #ffb36b; }
    .lc-box .lc-err { color: #ff6b6b; }
    .lc-box label { display: flex; gap: 8px; align-items: center; margin: 12px 0 6px; }
    .lc-box input[type=password] { width: 100%; box-sizing: border-box; margin: 4px 0; padding: 9px 10px;
      border-radius: 8px; border: 1px solid #444; background: #111; color: #eee; font: inherit; }
    .lc-row { display: flex; gap: 10px; flex-wrap: wrap; margin-top: 16px; }
    .lc-box button { border-radius: 20px; padding: 8px 16px; font: 600 14px system-ui, sans-serif;
      cursor: pointer; border: 1px solid #00ff66; background: transparent; color: #00ff66; }
    .lc-box button.lc-primary { background: #00ff66; color: #000; }
    .lc-box button.lc-plain { border-color: #444; color: #ccc; }
    .lc-box button:disabled { opacity: .5; cursor: default; }
    .lc-list button { display: block; width: 100%; text-align: left; margin: 6px 0; border-radius: 10px;
      border-color: #333; color: #eee; font-weight: 500; }
    .lc-list small { display: block; color: #999; font-weight: 400; }
  `;
  document.head.appendChild(style);

  const button = document.createElement("button");
  button.className = "lc-btn";
  button.innerHTML = '<span class="lc-dot"></span><span class="lc-label"></span>';
  button.addEventListener("click", () => openSettings());
  document.body.appendChild(button);

  function el(tag, props = {}, ...children) {
    const e = document.createElement(tag);
    Object.assign(e, props);
    e.append(...children.filter((c) => c != null));
    return e;
  }

  function render() {
    const dot = button.querySelector(".lc-dot");
    const label = button.querySelector(".lc-label");
    const show = (text, color) => {
      label.textContent = text;
      dot.style.background = color;
    };
    const google = connected();
    const file = fileOn();
    if (!google && !file) {
      show(GOOGLE ? "Back up your wallet" : "Back up to iCloud or Proton Drive", "#777");
    } else if (google && status.error) {
      show("Drive backup: problem", "#ff6b6b");
    } else if (file && fileNeedsSave().length) {
      show("Backup: save a new copy", "#ffb36b");
    } else if (google && (status.busy || pending.size)) {
      show("Drive backup: saving…", "#ffb36b");
    } else {
      show(google ? "Drive backup: on" : "Backup: saved", "#00ff66");
    }
  }

  let dialog = null;
  function openDialog(...content) {
    closeDialog();
    const box = el("div", { className: "lc-box" }, ...content);
    dialog = el("div", { className: "lc-back" }, box);
    dialog.setAttribute("data-liana-overlay", "");
    dialog.addEventListener("click", (e) => e.target === dialog && closeDialog());
    // Keep keys and pointer events away from the app underneath.
    for (const t of ["keydown", "keyup", "pointerdown", "pointerup", "wheel", "touchend"]) {
      dialog.addEventListener(t, (e) => e.stopPropagation());
    }
    document.body.appendChild(dialog);
    return box;
  }
  function closeDialog() {
    dialog?.remove();
    dialog = null;
    if (signInCancel) {
      signInCancel();
      signInCancel = null;
    }
  }

  function passphraseFields(checked = false) {
    const encrypt = el("input", { type: "checkbox", checked });
    const pass = el("input", { type: "password", placeholder: "Passphrase", autocomplete: "new-password" });
    const again = el("input", { type: "password", placeholder: "Passphrase again", autocomplete: "new-password" });
    const fields = el(
      "div",
      { hidden: !checked },
      pass,
      again,
      el("p", {
        className: "lc-warn",
        textContent:
          "Write it down. Without this passphrase the backup can't be restored, and nobody can recover it for you.",
      }),
    );
    encrypt.addEventListener("change", () => (fields.hidden = !encrypt.checked));
    const node = el(
      "div",
      {},
      el("label", {}, encrypt, "Encrypt the backup with a passphrase"),
      fields,
    );
    // The key to use, or null for no encryption. Throws if the passphrase isn't usable.
    const read = async () => {
      if (!encrypt.checked) return null;
      if (pass.value.length < 8) throw new Error("Use a passphrase of at least 8 characters.");
      if (pass.value !== again.value) throw new Error("The two passphrases are different.");
      const salt = random(16);
      return { salt: b64(salt), key: await deriveKey(pass.value, salt) };
    };
    return { node, read };
  }

  async function applyEncryption(choice) {
    if (choice) {
      await storeKey(choice.key);
      update((s) => {
        s.encrypt = true;
        s.salt = choice.salt;
      });
    } else {
      await forgetKey().catch(() => {});
      update((s) => {
        s.encrypt = false;
        delete s.salt;
      });
    }
  }

  function openSettings() {
    if (fileOn()) return openFileSettings();
    if (connected()) return openGoogleSettings();
    if (!GOOGLE) return openFileSetup();
    // Nothing set up yet: let the user choose.
    const google = el("button", { className: "lc-primary", textContent: "Google Drive" });
    google.addEventListener("click", () => openGoogleSettings());
    const file = el("button", { textContent: "iCloud, Proton Drive or another drive" });
    file.addEventListener("click", () => openFileSetup());
    openDialog(
      el("h2", { textContent: "Back up your wallet" }),
      el("p", {
        textContent:
          "Keep a copy of your wallet (its descriptor, labels and settings, not your private keys) where you can find it if this browser loses it.",
      }),
      el("p", { textContent: "Google Drive: automatic, each time the wallet changes." }),
      el("p", {
        textContent:
          "iCloud, Proton Drive or another drive: you save the backup file there, and Liana reminds you when the wallet changed and a new copy is needed.",
      }),
      el("div", { className: "lc-row" }, google, file, cancelButton()),
    );
  }

  function openGoogleSettings() {
    if (!connected()) {
      const enc = passphraseFields();
      const err = el("p", { className: "lc-err" });
      const go = el("button", { className: "lc-primary", textContent: "Connect Google Drive" });
      go.addEventListener("click", async () => {
        err.textContent = "";
        let choice;
        try {
          // Checked before signing in; the key is derived after, the popup needs the click.
          if (enc.node.querySelector("input[type=checkbox]").checked) {
            const [p1, p2] = enc.node.querySelectorAll("input[type=password]");
            if (p1.value.length < 8) throw new Error("Use a passphrase of at least 8 characters.");
            if (p1.value !== p2.value) throw new Error("The two passphrases are different.");
          }
          go.disabled = true;
          // Set before signing in: until the key is stored (after sign-in, or after a full-page
          // sign-in, in "Change encryption"), uploads fail instead of going out unencrypted.
          const wantsEncryption = enc.node.querySelector("input[type=checkbox]").checked;
          if (wantsEncryption) update((s) => (s.encrypt = true));
          const signedIn = signIn();
          choice = await enc.read();
          await signedIn;
          signInCancel = null;
          await applyEncryption(choice);
          // Back up every wallet open in this session right away.
          for (const [id, b] of lastBackups) pending.set(id, b);
          closeDialog();
          sync();
        } catch (e) {
          err.textContent = e.message;
          go.disabled = false;
        }
      });
      openDialog(
        el("h2", { textContent: "Back up to Google Drive" }),
        el("p", {
          textContent:
            "Liana keeps an up-to-date backup of your wallets in a \"Liana backups\" folder of your Google Drive. It holds what's needed to restore a wallet: its descriptor, labels and settings. It does not hold your private keys, which stay on your signing devices.",
        }),
        el("p", {
          textContent:
            "Without encryption, anyone who can read the file can see your wallet's addresses and balances, but can't spend.",
        }),
        enc.node,
        err,
        el("div", { className: "lc-row" }, go, cancelButton()),
      );
      return;
    }

    const s = settings();
    const synced = Object.values(s.synced || {});
    const err = el("p", { className: "lc-err", textContent: status.error || "" });
    const now = el("button", { className: "lc-primary", textContent: "Back up now" });
    now.addEventListener("click", () => {
      for (const [id, b] of lastBackups) pending.set(id, b);
      closeDialog();
      sync();
    });
    const change = el("button", { className: "lc-plain", textContent: "Change encryption" });
    change.addEventListener("click", () => openEncryption());
    const off = el("button", { className: "lc-plain", textContent: "Disconnect" });
    off.addEventListener("click", async () => {
      await disconnect();
      closeDialog();
    });
    const other = el("button", { className: "lc-plain", textContent: "Also save to iCloud or Proton Drive" });
    other.addEventListener("click", () => (fileOn() ? openFileSettings() : openFileSetup()));
    openDialog(
      el("h2", { textContent: "Google Drive backup" }),
      el("p", {
        textContent: `Backups are saved to the "${FOLDER_NAME}" folder of your Google Drive each time a wallet changes${s.encrypt ? ", encrypted with your passphrase" : ""}.`,
      }),
      synced.length
        ? el(
            "div",
            {},
            ...synced.map((w) =>
              el("p", {
                textContent: `${w.name} (${w.network}): saved ${new Date(w.at).toLocaleString()}`,
              }),
            ),
          )
        : el("p", { textContent: "Open a wallet to back it up." }),
      err,
      el("div", { className: "lc-row" }, now, change, off, other, cancelButton("Close")),
    );
  }

  function openEncryption() {
    const enc = passphraseFields(!!settings().encrypt);
    const err = el("p", { className: "lc-err" });
    const save = el("button", { className: "lc-primary", textContent: "Save" });
    save.addEventListener("click", async () => {
      try {
        save.disabled = true;
        await applyEncryption(await enc.read());
        for (const [id, b] of lastBackups) pending.set(id, b);
        closeDialog();
        sync();
      } catch (e) {
        err.textContent = e.message;
        save.disabled = false;
      }
    });
    openDialog(
      el("h2", { textContent: "Backup encryption" }),
      el("p", { textContent: "Applies to the next backups. Earlier versions stay as they were." }),
      enc.node,
      err,
      el("div", { className: "lc-row" }, save, cancelButton()),
    );
  }

  function cancelButton(text = "Cancel", onClick) {
    const b = el("button", { className: "lc-plain", textContent: text });
    b.addEventListener("click", () => {
      closeDialog();
      onClick?.();
    });
    return b;
  }

  // Ask the user for a backup in their Drive. Resolves to { name, bytes } or null.
  function pickGoogle() {
    return new Promise((resolve) => {
      let settled = false;
      const finish = (v) => {
        if (settled) return;
        settled = true;
        closeDialog();
        resolve(v);
      };
      const err = el("p", { className: "lc-err" });

      const showList = async () => {
        const list = el("div", { className: "lc-list" }, el("p", { textContent: "Loading…" }));
        openDialog(
          el("h2", { textContent: "Restore from Google Drive" }),
          list,
          err,
          el("div", { className: "lc-row" }, cancelButton("Cancel", () => finish(null))),
        );
        try {
          const files = await listBackups();
          list.replaceChildren(
            ...(files.length
              ? files.map((f) => {
                  const b = el(
                    "button",
                    {},
                    f.name,
                    el("small", { textContent: new Date(f.modifiedTime).toLocaleString() }),
                  );
                  b.addEventListener("click", () => choose(f));
                  return b;
                })
              : [el("p", { textContent: `No backup in the "${FOLDER_NAME}" folder of this Google account.` })]),
          );
        } catch (e) {
          list.replaceChildren();
          err.textContent = e.message;
        }
      };

      const choose = async (f) => {
        try {
          const bytes = await download(f.id);
          const env = envelope(bytes);
          if (!env) {
            await applyEncryption(null);
            setStatus({ error: null });
            return finish({ name: f.name, bytes });
          }
          askPassphrase(f, env);
        } catch (e) {
          err.textContent = e.message;
        }
      };

      const askPassphrase = (f, env) => {
        const pass = el("input", { type: "password", placeholder: "Passphrase", autocomplete: "current-password" });
        const perr = el("p", { className: "lc-err" });
        const ok = el("button", { className: "lc-primary", textContent: "Decrypt" });
        const run = async () => {
          ok.disabled = true;
          try {
            const bytes = await decrypt(env, pass.value);
            // Keep this device's next backups encrypted with the same passphrase.
            const salt = random(16);
            await applyEncryption({ salt: b64(salt), key: await deriveKey(pass.value, salt) });
            setStatus({ error: null });
            finish({ name: f.name.replace(".encrypted", ""), bytes });
          } catch {
            perr.textContent = "Wrong passphrase.";
            ok.disabled = false;
          }
        };
        ok.addEventListener("click", run);
        pass.addEventListener("keydown", (e) => e.key === "Enter" && run());
        openDialog(
          el("h2", { textContent: "Encrypted backup" }),
          el("p", { textContent: `Enter the passphrase of "${f.name}".` }),
          pass,
          perr,
          el("div", { className: "lc-row" }, ok, cancelButton("Cancel", () => finish(null))),
        );
        pass.focus();
      };

      if (connected()) return showList();
      const go = el("button", { className: "lc-primary", textContent: "Sign in to Google Drive" });
      go.addEventListener("click", async () => {
        go.disabled = true;
        err.textContent = "";
        try {
          // Until a backup is restored (which tells whether it was encrypted) or the user
          // chooses in the settings, this device's backups wait instead of going out unencrypted.
          update((s) => (s.encrypt = true));
          await signIn();
          signInCancel = null;
          showList();
        } catch (e) {
          err.textContent = e.message;
          go.disabled = false;
        }
      });
      openDialog(
        el("h2", { textContent: "Restore from Google Drive" }),
        el("p", { textContent: "Sign in to the Google account your Liana backups are saved to." }),
        err,
        el("div", { className: "lc-row" }, go, cancelButton("Cancel", () => finish(null))),
      );
    });
  }

  // --- Backup file saved to any drive: iCloud Drive, Proton Drive... ---

  // { on, encrypt, salt, saved: { [walletId]: { name, network, at, hash } } }
  const FILE_SETTINGS = "liana-filebackup";
  const FILE_KEY = "file-backup";
  const fileSettings = () => JSON.parse(localStorage.getItem(FILE_SETTINGS) || "{}");
  const updateFile = (f) => {
    const s = fileSettings();
    f(s);
    localStorage.setItem(FILE_SETTINGS, JSON.stringify(s));
    prepareFiles();
    render();
  };
  const fileOn = () => !!fileSettings().on;

  // What a backup holds, without its date: two backups with the same hash are the same.
  async function backupHash(json) {
    let text = json;
    try {
      const b = JSON.parse(json);
      delete b.date;
      text = JSON.stringify(b);
    } catch {}
    const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
    return b64(hash);
  }

  // Wallets whose latest backup isn't the one last saved.
  const fileNeedsSave = () => {
    const saved = fileSettings().saved || {};
    return [...lastBackups].filter(([id, b]) => b.hash && saved[id]?.hash !== b.hash);
  };

  // Share sheets refuse some file types (Chrome on Android takes no .json): those get the
  // backup as a .txt file, which Liana imports all the same.
  const shareable = (file) => {
    try {
      return !!navigator.canShare?.({ files: [file] });
    } catch {
      return false;
    }
  };

  // The files to save, made ahead: browsers only open the share sheet or save dialog right in the
  // tap, so encrypting can't happen in between. { [walletId]: { file, hash } }
  let prepared = new Map();
  let preparing = Promise.resolve();
  function prepareFiles() {
    preparing = (async () => {
      const s = fileSettings();
      const key = s.encrypt ? await storedKey(FILE_KEY).catch(() => null) : null;
      const next = new Map();
      for (const [id, b] of lastBackups) {
        if (!b.hash) continue;
        if (s.encrypt && (!key || !s.salt)) continue;
        const content = s.encrypt ? await encryptWith(b.json, key, s.salt) : b.json;
        const safe = b.name.replace(/[\\/:*?"<>|]/g, "_");
        const base = `Liana - ${safe} (${b.network})${s.encrypt ? ".encrypted" : ""}`;
        let file = new File([content], `${base}.json`, { type: "application/json" });
        if (navigator.canShare && !shareable(file)) {
          const txt = new File([content], `${base}.txt`, { type: "text/plain" });
          if (shareable(txt)) file = txt;
        }
        next.set(id, { id, file, hash: b.hash, name: b.name, network: b.network });
      }
      prepared = next;
    })().catch((e) => console.warn("Backup file:", e));
    return preparing;
  }

  // Phones and tablets: the share sheet ("Save to Files", then iCloud Drive or Proton Drive; or
  // the Proton Drive app). Computers: the save dialog, to the iCloud Drive or Proton Drive folder,
  // or a download where there's no save dialog. Must be called from a tap or click.
  // Resolves to true when saved, false when the user cancelled.
  async function saveFiles(entries) {
    const files = entries.map((e) => e.file);
    const touch = navigator.maxTouchPoints > 0;
    if (touch && files.every(shareable) && navigator.canShare({ files })) {
      try {
        await navigator.share({ files, title: "Liana wallet backup" });
        return true;
      } catch (e) {
        if (e.name === "AbortError") return false;
        throw e;
      }
    }
    if (window.showSaveFilePicker) {
      for (const file of files) {
        let handle;
        try {
          handle = await window.showSaveFilePicker({
            suggestedName: file.name,
            types: [{ description: "Liana backup", accept: { [file.type]: [file.name.slice(file.name.lastIndexOf("."))] } }],
          });
        } catch (e) {
          if (e.name === "AbortError") return false;
          throw e;
        }
        const w = await handle.createWritable();
        await w.write(file);
        await w.close();
      }
      return true;
    }
    for (const file of files) {
      const a = el("a", { href: URL.createObjectURL(file), download: file.name });
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(a.href), 60000);
    }
    return true;
  }

  async function applyFileEncryption(choice) {
    if (choice) await storeKey(choice.key, FILE_KEY);
    else await forgetKey(FILE_KEY).catch(() => {});
    updateFile((s) => {
      s.encrypt = !!choice;
      if (choice) s.salt = choice.salt;
      else delete s.salt;
      // Saved copies were made with the earlier choice.
      s.saved = {};
    });
    await preparing;
  }

  const howTo = () =>
    el("p", {
      textContent:
        navigator.maxTouchPoints > 0
          ? 'On iPhone, choose "Save to Files", then iCloud Drive or Proton Drive. On Android, choose Proton Drive or another drive app.'
          : "Save it in your iCloud Drive or Proton Drive folder, or anywhere you keep safe.",
    });

  function openFileSetup() {
    const enc = passphraseFields(true);
    const err = el("p", { className: "lc-err" });
    const go = el("button", { className: "lc-primary", textContent: "Continue" });
    go.addEventListener("click", async () => {
      err.textContent = "";
      go.disabled = true;
      try {
        const choice = await enc.read();
        updateFile((s) => (s.on = true));
        await applyFileEncryption(choice);
        openFileSettings();
      } catch (e) {
        err.textContent = e.message;
        go.disabled = false;
      }
    });
    openDialog(
      el("h2", { textContent: "Back up to iCloud or Proton Drive" }),
      el("p", {
        textContent:
          "Liana makes a backup file of your wallet: its descriptor, labels and settings. It does not hold your private keys, which stay on your signing devices. You save it to iCloud Drive, Proton Drive or any other drive, and Liana tells you when the wallet changed and a new copy is needed.",
      }),
      el("p", {
        textContent:
          "Without encryption, anyone who can read the file can see your wallet's addresses and balances, but can't spend.",
      }),
      enc.node,
      err,
      el("div", { className: "lc-row" }, go, cancelButton()),
    );
  }

  function openFileSettings() {
    const s = fileSettings();
    const err = el("p", { className: "lc-err" });
    const todo = fileNeedsSave();
    const ready = [...prepared.values()];
    const save = el("button", {
      className: "lc-primary",
      textContent: todo.length ? "Save the backup" : "Save a copy",
      disabled: !ready.length,
    });
    save.addEventListener("click", () => {
      err.textContent = "";
      // No await before saveFiles: the share sheet needs the tap.
      saveFiles(ready).then(
        (saved) => {
          if (!saved) return;
          updateFile((s) => {
            s.saved = s.saved || {};
            for (const r of ready) {
              s.saved[r.id] = { name: r.name, network: r.network, hash: r.hash, at: Date.now() };
            }
          });
          closeDialog();
        },
        (e) => (err.textContent = e.message),
      );
    });
    const change = el("button", { className: "lc-plain", textContent: "Change encryption" });
    change.addEventListener("click", () => openFileEncryption());
    const off = el("button", { className: "lc-plain", textContent: "Turn off" });
    off.addEventListener("click", async () => {
      await forgetKey(FILE_KEY).catch(() => {});
      localStorage.removeItem(FILE_SETTINGS);
      prepareFiles();
      render();
      closeDialog();
    });
    const google = GOOGLE
      ? el("button", { className: "lc-plain", textContent: connected() ? "Google Drive backup" : "Also back up to Google Drive" })
      : null;
    google?.addEventListener("click", () => openGoogleSettings());
    const saved = Object.values(s.saved || {});
    openDialog(
      el("h2", { textContent: "Backup to iCloud or Proton Drive" }),
      !lastBackups.size
        ? el("p", { textContent: "Open a wallet to back it up." })
        : todo.length
          ? el("p", {
              className: "lc-warn",
              textContent: `The wallet changed since the last saved backup: save a new copy${s.encrypt ? " (encrypted with your passphrase)" : ""}.`,
            })
          : el("p", { textContent: `Your backup is up to date${s.encrypt ? ", encrypted with your passphrase" : ""}.` }),
      howTo(),
      ...saved.map((w) =>
        el("p", { textContent: `${w.name} (${w.network}): saved ${new Date(w.at).toLocaleString()}` }),
      ),
      err,
      el("div", { className: "lc-row" }, save, change, off, google, cancelButton("Close")),
    );
  }

  function openFileEncryption() {
    const enc = passphraseFields(!!fileSettings().encrypt);
    const err = el("p", { className: "lc-err" });
    const save = el("button", { className: "lc-primary", textContent: "Save" });
    save.addEventListener("click", async () => {
      try {
        save.disabled = true;
        await applyFileEncryption(await enc.read());
        openFileSettings();
      } catch (e) {
        err.textContent = e.message;
        save.disabled = false;
      }
    });
    openDialog(
      el("h2", { textContent: "Backup encryption" }),
      el("p", { textContent: "Applies to the next copies you save. Earlier copies stay as they were." }),
      enc.node,
      err,
      el("div", { className: "lc-row" }, save, cancelButton()),
    );
  }

  // Ask for a backup file (from iCloud Drive, Proton Drive, anywhere the file picker reaches),
  // decrypting it if needed. Resolves to { name, bytes } or null.
  function pickFile() {
    return new Promise((resolve) => {
      let settled = false;
      const finish = (v) => {
        if (settled) return;
        settled = true;
        closeDialog();
        resolve(v);
      };
      const err = el("p", { className: "lc-err" });
      const input = el("input", { type: "file", hidden: true });
      const choose = el("button", { className: "lc-primary", textContent: "Choose the backup file" });
      choose.addEventListener("click", () => input.click());
      input.addEventListener("change", async () => {
        const file = input.files?.[0];
        if (!file) return;
        err.textContent = "";
        try {
          const bytes = new Uint8Array(await file.arrayBuffer());
          const env = envelope(bytes);
          if (!env) {
            // This device's next copies are saved like the restored one: not encrypted.
            updateFile((s) => (s.on = true));
            await applyFileEncryption(null);
            return finish({ name: file.name, bytes });
          }
          askPassphrase(file.name, env);
        } catch (e) {
          err.textContent = e.message;
        }
      });

      const askPassphrase = (name, env) => {
        const pass = el("input", { type: "password", placeholder: "Passphrase", autocomplete: "current-password" });
        const perr = el("p", { className: "lc-err" });
        const ok = el("button", { className: "lc-primary", textContent: "Decrypt" });
        const run = async () => {
          ok.disabled = true;
          let bytes;
          try {
            bytes = await decrypt(env, pass.value);
          } catch {
            perr.textContent = "Wrong passphrase.";
            ok.disabled = false;
            return;
          }
          // Keep this device's next copies encrypted with the same passphrase.
          const salt = random(16);
          updateFile((s) => (s.on = true));
          await applyFileEncryption({ salt: b64(salt), key: await deriveKey(pass.value, salt) });
          finish({ name: name.replace(".encrypted", "").replace(/\.txt$/, ".json"), bytes });
        };
        ok.addEventListener("click", run);
        pass.addEventListener("keydown", (e) => e.key === "Enter" && run());
        openDialog(
          el("h2", { textContent: "Encrypted backup" }),
          el("p", { textContent: `Enter the passphrase of "${name}".` }),
          pass,
          perr,
          el("div", { className: "lc-row" }, ok, cancelButton("Cancel", () => finish(null))),
        );
        pass.focus();
      };

      openDialog(
        el("h2", { textContent: "Restore from iCloud, Proton Drive or a file" }),
        el("p", {
          textContent:
            navigator.maxTouchPoints > 0
              ? "Choose the backup you saved from Liana. On iPhone, tap Browse to see iCloud Drive and Proton Drive."
              : "Choose the backup you saved from Liana, in your iCloud Drive or Proton Drive folder or anywhere else.",
        }),
        el("p", { textContent: "Encrypted backups ask for their passphrase." }),
        input,
        err,
        el("div", { className: "lc-row" }, choose, cancelButton("Cancel", () => finish(null))),
      );
    });
  }

  window.lianaCloud = {
    available: () => true,
    backupChanged(walletId, name, network, json) {
      const b = { name: name.replace(/[⁦-⁩]/g, ""), network, json };
      lastBackups.set(walletId, b);
      backupHash(json).then((hash) => {
        if (lastBackups.get(walletId) !== b) return;
        b.hash = hash;
        prepareFiles();
        render();
      });
      if (!connected()) return;
      pending.set(walletId, b);
      render();
      sync();
    },
    // Where backups can be restored from, for Liana's wallet import screen.
    restoreSources: () => [
      ...(GOOGLE
        ? [{ id: "gdrive", title: "Restore from Google Drive", subtitle: "Backups synced from Liana in the browser" }]
        : []),
      {
        id: "file",
        title: "Restore from iCloud, Proton Drive or a file",
        subtitle: "A backup saved from Liana in the browser, encrypted or not",
      },
    ],
    pick: (source) => (source === "gdrive" ? pickGoogle() : pickFile()),
  };

  // Coming back from a full-page sign-in (where popups aren't available).
  const pend = JSON.parse(localStorage.getItem(PENDING) || "null");
  const cb = JSON.parse(localStorage.getItem(CALLBACK) || "null");
  if (pend?.mode === "redirect" && cb) {
    localStorage.removeItem(PENDING);
    localStorage.removeItem(CALLBACK);
    finishSignIn(cb, pend).then(
      () => render(),
      (e) => setStatus({ error: e.message }),
    );
  }

  render();
})();
