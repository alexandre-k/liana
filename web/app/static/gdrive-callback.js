// See gdrive-callback.html. In a separate file so that a strict CSP (script-src 'self') applies.
(() => {
  const params = new URLSearchParams(location.search);
  const result = {
    code: params.get("code"),
    state: params.get("state"),
    error: params.get("error"),
  };
  localStorage.setItem("liana-gdrive-callback", JSON.stringify(result));
  try {
    const channel = new BroadcastChannel("liana-gdrive-callback");
    channel.postMessage(result);
    channel.close();
  } catch (e) {
    // The storage event above reaches the app too.
  }
  const pending = JSON.parse(localStorage.getItem("liana-gdrive-pending") || "null");
  if (pending && pending.mode === "redirect") {
    location.replace("./");
  } else {
    window.close();
    document.querySelector("p").textContent = "Signed in. You can close this window.";
  }
})();
