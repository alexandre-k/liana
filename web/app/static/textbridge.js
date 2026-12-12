// Typing, copy and paste for Liana's text fields, phones included (see web/app/src/textbridge.rs).
//
// The app reports where its text fields are and which one has the focus. A tap on a text field
// focuses a hidden textarea, which brings up the phone's keyboard (it has to happen while handling
// the tap, or iOS won't show the keyboard). What is typed or pasted there is forwarded to the
// canvas as key presses, which is what iced listens to.

const SENTINEL = " "; // Kept in the textarea so that Backspace on an empty field still fires.

const ta = document.createElement("textarea");
for (const [k, v] of Object.entries({
  autocapitalize: "off",
  autocomplete: "off",
  autocorrect: "off",
  spellcheck: "false",
  "aria-hidden": "true",
  tabindex: "-1",
})) ta.setAttribute(k, v);
Object.assign(ta.style, {
  position: "fixed",
  left: "0px",
  top: "0px",
  width: "1px",
  height: "1px",
  opacity: "0",
  border: "0",
  padding: "0",
  margin: "0",
  resize: "none",
  overflow: "hidden",
  // 16px or more, or iOS zooms the page in on focus.
  fontSize: "16px",
  caretColor: "transparent",
  color: "transparent",
  background: "transparent",
  pointerEvents: "none",
});
ta.value = SENTINEL;

let fields = [];
let focused = -1;
let scale = 1;
let lastPointer = "mouse";
let clipboardText = null;
// After a tap on a field, the app's report that the field has the focus may come a moment later:
// until then, a report of no focus is stale and must not close the keyboard.
let tapGraceUntil = 0;

const canvas = () => document.querySelector("canvas");

function fieldRect(i) {
  const c = canvas();
  if (!c) return null;
  const r = c.getBoundingClientRect();
  return {
    left: r.left + fields[i * 4] * scale,
    top: r.top + fields[i * 4 + 1] * scale,
    width: fields[i * 4 + 2] * scale,
    height: fields[i * 4 + 3] * scale,
  };
}

function hit(x, y) {
  for (let i = 0; i < fields.length / 4; i++) {
    const r = fieldRect(i);
    if (r && x >= r.left && x <= r.left + r.width && y >= r.top && y <= r.top + r.height) return i;
  }
  return -1;
}

function placeOver(i) {
  const r = fieldRect(i);
  if (!r) return;
  ta.style.left = `${r.left}px`;
  ta.style.top = `${r.top}px`;
  ta.style.width = `${Math.max(1, r.width)}px`;
  ta.style.height = `${Math.max(1, r.height)}px`;
}

function openKeyboard() {
  ta.value = SENTINEL;
  ta.focus({ preventScroll: true });
  ta.setSelectionRange(SENTINEL.length, SENTINEL.length);
}

// Page elements drawn over the app (such as the cloud drive dialog, cloud.js) are marked with
// this attribute; while one is open, the bridge leaves the focus alone.
const overlayOpen = () => document.querySelector("[data-liana-overlay]") !== null;

// Called by the app after every update.
window.lianaTextFields = (rects, focusedIndex, scaleFactor) => {
  fields = Array.from(rects);
  focused = focusedIndex;
  scale = scaleFactor;
  if (overlayOpen()) return;
  if (focused < 0) {
    if (document.activeElement === ta && performance.now() > tapGraceUntil) ta.blur();
    return;
  }
  tapGraceUntil = 0;
  placeOver(focused);
  // With a mouse and a physical keyboard there's no keyboard to bring up: follow the app's focus.
  if (lastPointer !== "touch" && document.activeElement !== ta) openKeyboard();
};

document.addEventListener("pointerdown", (e) => (lastPointer = e.pointerType), { capture: true });
document.addEventListener(
  "touchend",
  (e) => {
    const t = e.changedTouches[0];
    if (!t || overlayOpen()) return;
    const i = hit(t.clientX, t.clientY);
    if (i >= 0) {
      placeOver(i);
      tapGraceUntil = performance.now() + 1000;
      openKeyboard();
    }
  },
  { capture: true, passive: true },
);

// --- Forwarding to the canvas. ---

function send(type, init) {
  const c = canvas();
  if (c) c.dispatchEvent(new KeyboardEvent(type, { bubbles: true, cancelable: true, ...init }));
}

function pressKey(key, code = "") {
  send("keydown", { key, code });
  send("keyup", { key, code });
}

function typeText(text) {
  for (const ch of text.replace(/\r\n?/g, "\n")) {
    if (ch === "\n") pressKey("Enter", "Enter");
    else pressKey(ch);
  }
}

function keyInit(e) {
  return {
    key: e.key,
    code: e.code,
    location: e.location,
    repeat: e.repeat,
    ctrlKey: e.ctrlKey,
    shiftKey: e.shiftKey,
    altKey: e.altKey,
    metaKey: e.metaKey,
  };
}

// Physical keyboards (and iOS's on-screen one, which reports real keys): forward key presses.
// Keyboards that report no key (Android) go through the input events below.
ta.addEventListener("keydown", (e) => {
  if (e.isComposing || e.key === "Unidentified" || e.key === "Process" || e.keyCode === 229) return;
  // Let the browser paste, then type what was pasted (iced can't read the clipboard here).
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "v") return;
  e.preventDefault();
  send("keydown", keyInit(e));
});
ta.addEventListener("keyup", (e) => {
  if (e.key === "Unidentified" || e.key === "Process" || e.keyCode === 229) return;
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "v") return;
  send("keyup", keyInit(e));
});

let composing = false;
function flush() {
  const value = ta.value;
  if (value.length < SENTINEL.length) {
    pressKey("Backspace", "Backspace");
  } else if (value.startsWith(SENTINEL)) {
    typeText(value.slice(SENTINEL.length));
  } else {
    typeText(value);
  }
  ta.value = SENTINEL;
  ta.setSelectionRange(SENTINEL.length, SENTINEL.length);
}
ta.addEventListener("compositionstart", () => (composing = true));
ta.addEventListener("compositionend", () => {
  composing = false;
  flush();
});
ta.addEventListener("input", (e) => {
  if (composing || e.isComposing) return;
  if (e.inputType && e.inputType.startsWith("delete") && ta.value.length >= SENTINEL.length) {
    // A deletion that didn't eat the sentinel, such as a forward delete.
    pressKey(e.inputType === "deleteContentForward" ? "Delete" : "Backspace");
    ta.value = SENTINEL;
    return;
  }
  flush();
});
ta.addEventListener("paste", (e) => {
  const text = e.clipboardData && e.clipboardData.getData("text/plain");
  if (text) clipboardText = text;
});

// --- Clipboard, for the app's copy buttons (see web/app/patches/window_clipboard). ---

window.lianaClipboardWrite = (text) => {
  clipboardText = text;
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(text).catch((e) => console.warn("Copy failed:", e));
  } else {
    // Older browsers: copy through a selected textarea.
    const tmp = document.createElement("textarea");
    tmp.value = text;
    document.body.appendChild(tmp);
    tmp.select();
    document.execCommand("copy");
    tmp.remove();
  }
};
window.lianaClipboardRead = () => clipboardText;
document.addEventListener("paste", (e) => {
  const text = e.clipboardData && e.clipboardData.getData("text/plain");
  if (text) clipboardText = text;
});

document.body.appendChild(ta);
