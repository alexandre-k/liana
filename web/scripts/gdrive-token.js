// Reference server side of the Google Drive backup (web/app/static/cloud.js), for nginx njs.
//
// Google only gives a long-lived (refresh) token to a "Web application" OAuth client when the
// request carries the client secret, which can't be in a web page. These two endpoints add it,
// and nothing else: they keep no state and see no wallet data (backups go from the browser to
// Google Drive directly).
//
//   POST gdrive/token    {"code", "code_verifier", "redirect_uri"} -> Google's token answer
//   POST gdrive/refresh  {"refresh_token"}                        -> Google's token answer
//
// nginx.conf:
//   env LIANA_GOOGLE_CLIENT_ID;  env LIANA_GOOGLE_CLIENT_SECRET;   (main context)
//   js_import gdrive from /etc/nginx/njs/gdrive-token.js;           (http context)
//   resolver <a DNS server>;  js_fetch_trusted_certificate /etc/ssl/certs/ca-certificates.crt;
//   location = /gdrive/token   { limit_except POST { deny all; } js_content gdrive.token; }
//   location = /gdrive/refresh { limit_except POST { deny all; } js_content gdrive.refresh; }

const TOKEN_URL = "https://oauth2.googleapis.com/token";

function form(params) {
  return Object.keys(params)
    .map((k) => `${encodeURIComponent(k)}=${encodeURIComponent(params[k])}`)
    .join("&");
}

async function forward(r, params) {
  try {
    const res = await ngx.fetch(TOKEN_URL, {
      method: "POST",
      headers: { "Content-Type": "application/x-www-form-urlencoded" },
      body: form(
        Object.assign(
          {
            client_id: process.env.LIANA_GOOGLE_CLIENT_ID,
            client_secret: process.env.LIANA_GOOGLE_CLIENT_SECRET,
          },
          params,
        ),
      ),
    });
    const body = await res.text();
    r.headersOut["Content-Type"] = "application/json";
    r.headersOut["Cache-Control"] = "no-store";
    r.return(res.status, body);
  } catch (e) {
    r.return(502, JSON.stringify({ error: "upstream", error_description: String(e) }));
  }
}

function body(r) {
  try {
    return JSON.parse(r.requestText || "{}");
  } catch (e) {
    return {};
  }
}

const str = (v) => typeof v === "string" && v.length > 0 && v.length < 4096;

async function token(r) {
  const b = body(r);
  if (!str(b.code) || !str(b.code_verifier) || !str(b.redirect_uri)) {
    return r.return(400, JSON.stringify({ error: "invalid_request" }));
  }
  // Only this app's own callback page.
  const origin = `https://${r.headersIn.Host}/`;
  if (b.redirect_uri !== `${origin}gdrive-callback.html`) {
    return r.return(400, JSON.stringify({ error: "invalid_redirect_uri" }));
  }
  await forward(r, {
    grant_type: "authorization_code",
    code: b.code,
    code_verifier: b.code_verifier,
    redirect_uri: b.redirect_uri,
  });
}

async function refresh(r) {
  const b = body(r);
  if (!str(b.refresh_token)) return r.return(400, JSON.stringify({ error: "invalid_request" }));
  await forward(r, { grant_type: "refresh_token", refresh_token: b.refresh_token });
}

export default { token, refresh };
