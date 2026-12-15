// "Connect a Ledger" button, in browsers with WebUSB (desktop Chrome and Edge, Chrome on
// Android; not iPhone). A site may only use a USB device the user picked in the browser's own
// prompt, which needs a click; once allowed, Liana's signing device screens find the Ledger by
// themselves (see web/app/src/ledger.rs).
(() => {
  if (!navigator.usb) return;
  const LEDGER_VENDOR_ID = 0x2c97;
  const DISMISSED = "liana-ledger-button-dismissed";

  const bar = document.createElement("div");
  Object.assign(bar.style, {
    position: "fixed",
    right: "12px",
    bottom: "12px",
    display: "none",
    alignItems: "center",
    gap: "8px",
    padding: "6px 6px 6px 14px",
    borderRadius: "20px",
    border: "1px solid #00ff66",
    background: "#202020",
    color: "#00ff66",
    font: "600 13px system-ui, sans-serif",
    zIndex: "10",
  });
  const connect = document.createElement("button");
  connect.textContent = "Connect a Ledger";
  const close = document.createElement("button");
  close.textContent = "×";
  close.title = "Hide";
  for (const b of [connect, close]) {
    Object.assign(b.style, {
      border: "0",
      background: "transparent",
      color: "inherit",
      font: "inherit",
      cursor: "pointer",
      padding: "2px 6px",
    });
  }
  close.style.fontSize = "16px";
  bar.append(connect, close);
  document.body.appendChild(bar);

  async function update() {
    let allowed = false;
    try {
      allowed = (await navigator.usb.getDevices()).some((d) => d.vendorId === LEDGER_VENDOR_ID);
    } catch (e) {
      console.warn("WebUSB:", e);
    }
    const dismissed = sessionStorage.getItem(DISMISSED) === "1";
    bar.style.display = allowed || dismissed ? "none" : "flex";
  }

  connect.addEventListener("click", async () => {
    try {
      await navigator.usb.requestDevice({ filters: [{ vendorId: LEDGER_VENDOR_ID }] });
    } catch (e) {
      // The user closed the prompt.
    }
    update();
  });
  close.addEventListener("click", () => {
    sessionStorage.setItem(DISMISSED, "1");
    update();
  });
  navigator.usb.addEventListener("connect", update);
  navigator.usb.addEventListener("disconnect", update);
  update();
})();
