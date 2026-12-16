import {
  CORS_HEADERS,
  type Env,
  jsonResponse,
  kvDelete,
  kvGetJson,
  kvPutJson,
} from "./store";
import { verifyForgeKey } from "./forge";

export const OAUTH_ACCESS_PREFIX = "rs_at_";
const OAUTH_REFRESH_PREFIX = "rs_rt_";
const OAUTH_CODE_PREFIX = "rs_code_";
const OAUTH_CLIENT_PREFIX = "rs_client_";

const CLIENT_TTL_SECONDS = 7_776_000; // 90 days
const CODE_TTL_SECONDS = 300; // 5 minutes
const ACCESS_TTL_SECONDS = 2_592_000; // 30 days
const REFRESH_TTL_SECONDS = 7_776_000; // 90 days

interface OAuthClientRecord {
  clientId: string;
  clientName: string;
  redirectUris: string[];
  createdAt: number;
}

interface OAuthCodeRecord {
  clientId: string;
  redirectUri: string;
  codeChallenge?: string;
  codeChallengeMethod?: string;
  scope: string;
  forgeToken: string | null;
  createdAt: number;
}

export interface OAuthTokenRecord {
  clientId: string;
  scope: string;
  forgeToken: string | null;
  createdAt: number;
}

function randomToken(prefix: string, byteLength = 24): string {
  const bytes = new Uint8Array(byteLength);
  crypto.getRandomValues(bytes);
  let binary = "";
  for (let i = 0; i < bytes.length; i++) {
    binary += String.fromCharCode(bytes[i]);
  }
  const b64url = btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  return `${prefix}${b64url}`;
}

async function sha256Base64Url(input: string): Promise<string> {
  const data = new TextEncoder().encode(input);
  const digest = await crypto.subtle.digest("SHA-256", data);
  const bytes = new Uint8Array(digest);
  let binary = "";
  for (let i = 0; i < bytes.length; i++) {
    binary += String.fromCharCode(bytes[i]);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function isAllowedRedirectUri(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    if (parsed.protocol === "https:") return true;
    if (
      parsed.protocol === "http:" &&
      (parsed.hostname === "localhost" || parsed.hostname === "127.0.0.1")
    ) {
      return true;
    }
    return false;
  } catch {
    return false;
  }
}

export function extractBearerToken(request: Request): string | null {
  const auth = request.headers.get("authorization");
  if (!auth) return null;
  const match = auth.match(/^Bearer\s+(.+)$/i);
  return match ? match[1].trim() : null;
}

export function isOAuthAccessToken(token: string | null): token is string {
  return Boolean(token && token.startsWith(OAUTH_ACCESS_PREFIX));
}

export async function verifyOAuthRequest(
  request: Request,
  env: Env
): Promise<OAuthTokenRecord | null> {
  const token = extractBearerToken(request);
  if (!isOAuthAccessToken(token)) return null;
  return kvGetJson<OAuthTokenRecord>(env, `oauth:token:${token}`);
}

export function unauthorizedMcpResponse(request: Request): Response {
  const url = new URL(request.url);
  const metadataUrl = `${url.origin}/.well-known/oauth-protected-resource${url.pathname}`;
  return jsonResponse(
    {
      error: "unauthorized",
      error_description: "Link your ForgeGUI account via OAuth to use this MCP server.",
    },
    401,
    {
      "WWW-Authenticate": `Bearer resource_metadata="${metadataUrl}"`,
    }
  );
}

export function handleProtectedResourceMetadata(request: Request): Response {
  const url = new URL(request.url);
  const suffix = url.pathname.replace(/^\/\.well-known\/oauth-protected-resource/, "");
  const resource = suffix && suffix !== "/" ? `${url.origin}${suffix}` : url.origin;
  return jsonResponse({
    resource,
    authorization_servers: [url.origin],
    bearer_methods_supported: ["header"],
    scopes_supported: ["mcp:tools"],
  });
}

export function handleAuthServerMetadata(request: Request): Response {
  const origin = new URL(request.url).origin;
  return jsonResponse({
    issuer: origin,
    authorization_endpoint: `${origin}/oauth/authorize`,
    token_endpoint: `${origin}/oauth/token`,
    registration_endpoint: `${origin}/oauth/register`,
    response_types_supported: ["code"],
    grant_types_supported: ["authorization_code", "refresh_token"],
    code_challenge_methods_supported: ["S256"],
    token_endpoint_auth_methods_supported: ["none", "client_secret_post"],
    scopes_supported: ["mcp:tools"],
  });
}

export async function handleOAuthRegister(request: Request, env: Env): Promise<Response> {
  if (request.method !== "POST") {
    return jsonResponse({ error: "invalid_request", error_description: "Use POST." }, 405);
  }

  let body: {
    client_name?: unknown;
    redirect_uris?: unknown;
  } = {};
  try {
    body = (await request.json()) as typeof body;
  } catch {
    return jsonResponse({ error: "invalid_client_metadata", error_description: "Invalid JSON." }, 400);
  }

  const rawUris = Array.isArray(body.redirect_uris) ? body.redirect_uris : [];
  const redirectUris = rawUris.filter(
    (u): u is string => typeof u === "string" && isAllowedRedirectUri(u)
  );
  if (redirectUris.length === 0) {
    return jsonResponse(
      {
        error: "invalid_redirect_uri",
        error_description: "At least one valid https:// or localhost redirect_uri is required.",
      },
      400
    );
  }

  const clientId = randomToken(OAUTH_CLIENT_PREFIX, 16);
  const clientName =
    typeof body.client_name === "string" && body.client_name.trim()
      ? body.client_name.trim().slice(0, 120)
      : "MCP Client";

  const record: OAuthClientRecord = {
    clientId,
    clientName,
    redirectUris,
    createdAt: Date.now(),
  };

  await kvPutJson(env, `oauth:client:${clientId}`, record, CLIENT_TTL_SECONDS);

  return jsonResponse(
    {
      client_id: clientId,
      client_name: clientName,
      redirect_uris: redirectUris,
      grant_types: ["authorization_code", "refresh_token"],
      response_types: ["code"],
      token_endpoint_auth_method: "none",
    },
    201
  );
}

interface AuthorizeParams {
  clientId: string;
  redirectUri: string;
  state: string;
  codeChallenge: string;
  codeChallengeMethod: string;
  scope: string;
}

function renderAuthorizePage(params: AuthorizeParams, errorMsg?: string): Response {
  const errorBanner = errorMsg
    ? `<div class="error">${escapeHtml(errorMsg)}</div>`
    : "";

  const html = `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Link ForgeGUI · Ro-Studio MCP</title>
  <style>
    * { box-sizing: border-box; }
    body {
      font-family: system-ui, -apple-system, BlinkMacSystemFont, sans-serif;
      background: #0b0e14;
      color: #e6edf3;
      display: grid;
      place-items: center;
      min-height: 100vh;
      margin: 0;
      padding: 16px;
    }
    .card {
      width: 100%;
      max-width: 440px;
      padding: 28px;
      border-radius: 16px;
      background: #141923;
      border: 1px solid #2a3241;
      box-shadow: 0 18px 48px rgba(0, 0, 0, 0.45);
    }
    .pill {
      display: inline-block;
      padding: 4px 10px;
      border-radius: 999px;
      font-size: 11px;
      font-weight: 700;
      letter-spacing: 0.04em;
      background: #172845;
      color: #6cb4ff;
      margin-bottom: 14px;
    }
    h1 { margin: 0 0 8px; font-size: 21px; }
    p { margin: 0 0 16px; color: #9aa6b8; font-size: 14px; line-height: 1.5; }
    .steps {
      background: #0f131b;
      border: 1px solid #242c3a;
      border-radius: 10px;
      padding: 12px 14px;
      margin-bottom: 18px;
      font-size: 13px;
      color: #c5d0df;
      line-height: 1.55;
    }
    .steps a { color: #6cb4ff; text-decoration: none; font-weight: 600; }
    .steps a:hover { text-decoration: underline; }
    label {
      display: block;
      font-size: 13px;
      font-weight: 600;
      margin-bottom: 6px;
      color: #d6dfeb;
    }
    input[type="password"], input[type="text"] {
      width: 100%;
      padding: 11px 12px;
      border-radius: 10px;
      border: 1px solid #303b4e;
      background: #0b0e14;
      color: #f0f6fc;
      font-size: 14px;
      margin-bottom: 14px;
      outline: none;
    }
    input:focus { border-color: #4f9cff; }
    .error {
      background: #38181d;
      border: 1px solid #8a2c37;
      color: #ff9ca6;
      border-radius: 10px;
      padding: 10px 12px;
      font-size: 13px;
      margin-bottom: 14px;
      line-height: 1.45;
    }
    .btn {
      width: 100%;
      padding: 11px 14px;
      border-radius: 10px;
      border: none;
      font-size: 14px;
      font-weight: 600;
      cursor: pointer;
    }
    .btn-primary {
      background: #2f7cf6;
      color: #ffffff;
      margin-bottom: 10px;
    }
    .btn-primary:hover { background: #226ce0; }
    .btn-secondary {
      background: transparent;
      color: #9aa6b8;
      border: 1px solid #2d3646;
    }
    .btn-secondary:hover { background: #1b2230; color: #e6edf3; }
    .foot {
      margin-top: 14px;
      font-size: 12px;
      color: #788496;
      text-align: center;
    }
  </style>
</head>
<body>
  <div class="card">
    <span class="pill">RO-STUDIO + FORGEGUI MCP</span>
    <h1>Link your ForgeGUI account</h1>
    <p>Connect your personal ForgeGUI MCP API key so Claude can generate 3D models, icons, and audio using your own ForgeGUI account alongside Ro-Studio.</p>
    <div class="steps">
      1. Open <a href="https://forgegui.com" target="_blank" rel="noopener noreferrer">forgegui.com</a> and sign in.<br/>
      2. Go to <strong>Profile &rarr; MCP API keys</strong> and create a key.<br/>
      3. Paste it below to link your account.
    </div>
    ${errorBanner}
    <form method="POST" action="/oauth/authorize">
      <input type="hidden" name="client_id" value="${escapeHtml(params.clientId)}" />
      <input type="hidden" name="redirect_uri" value="${escapeHtml(params.redirectUri)}" />
      <input type="hidden" name="state" value="${escapeHtml(params.state)}" />
      <input type="hidden" name="code_challenge" value="${escapeHtml(params.codeChallenge)}" />
      <input type="hidden" name="code_challenge_method" value="${escapeHtml(params.codeChallengeMethod)}" />
      <input type="hidden" name="scope" value="${escapeHtml(params.scope)}" />

      <label for="forge_api_key">ForgeGUI MCP API Key</label>
      <input
        id="forge_api_key"
        name="forge_api_key"
        type="password"
        autocomplete="off"
        placeholder="Paste your ForgeGUI MCP API key"
      />
      <button class="btn btn-primary" type="submit" name="mode" value="link">Verify &amp; Link ForgeGUI</button>
      <button class="btn btn-secondary" type="submit" name="mode" value="skip">Continue with Ro-Studio only</button>
    </form>
    <div class="foot">Your key is verified live and stored per-session in Cloudflare KV.</div>
  </div>
</body>
</html>`;

  return new Response(html, {
    status: 200,
    headers: {
      "Content-Type": "text/html; charset=utf-8",
      "Cache-Control": "no-store",
    },
  });
}

async function validateAuthorizeTarget(
  env: Env,
  clientId: string,
  redirectUri: string
): Promise<string | null> {
  if (!clientId) return "Missing client_id.";
  if (!redirectUri || !isAllowedRedirectUri(redirectUri)) {
    return "Invalid or missing redirect_uri.";
  }
  const client = await kvGetJson<OAuthClientRecord>(env, `oauth:client:${clientId}`);
  if (client && !client.redirectUris.includes(redirectUri)) {
    return "redirect_uri does not match registered client.";
  }
  return null;
}

export async function handleOAuthAuthorize(request: Request, env: Env): Promise<Response> {
  if (request.method === "GET") {
    const url = new URL(request.url);
    const params: AuthorizeParams = {
      clientId: url.searchParams.get("client_id") ?? "",
      redirectUri: url.searchParams.get("redirect_uri") ?? "",
      state: url.searchParams.get("state") ?? "",
      codeChallenge: url.searchParams.get("code_challenge") ?? "",
      codeChallengeMethod: url.searchParams.get("code_challenge_method") ?? "S256",
      scope: url.searchParams.get("scope") ?? "mcp:tools",
    };

    const err = await validateAuthorizeTarget(env, params.clientId, params.redirectUri);
    if (err) {
      return jsonResponse({ error: "invalid_request", error_description: err }, 400);
    }

    return renderAuthorizePage(params);
  }

  if (request.method === "POST") {
    const form = new URLSearchParams(await request.text());
    const params: AuthorizeParams = {
      clientId: form.get("client_id") ?? "",
      redirectUri: form.get("redirect_uri") ?? "",
      state: form.get("state") ?? "",
      codeChallenge: form.get("code_challenge") ?? "",
      codeChallengeMethod: form.get("code_challenge_method") ?? "S256",
      scope: form.get("scope") ?? "mcp:tools",
    };

    const targetErr = await validateAuthorizeTarget(env, params.clientId, params.redirectUri);
    if (targetErr) {
      return jsonResponse({ error: "invalid_request", error_description: targetErr }, 400);
    }

    const mode = form.get("mode") ?? "link";
    const apiKey = (form.get("forge_api_key") ?? "").trim();
    let linkedForgeToken: string | null = null;

    if (mode !== "skip") {
      if (!apiKey) {
        return renderAuthorizePage(
          params,
          "Enter your ForgeGUI MCP API key, or tap 'Continue with Ro-Studio only'."
        );
      }
      const check = await verifyForgeKey(env, apiKey);
      if (!check.ok) {
        return renderAuthorizePage(
          params,
          `Could not verify ForgeGUI key: ${check.error}`
        );
      }
      linkedForgeToken = apiKey;
    }

    const code = randomToken(OAUTH_CODE_PREFIX, 24);
    const codeRecord: OAuthCodeRecord = {
      clientId: params.clientId,
      redirectUri: params.redirectUri,
      codeChallenge: params.codeChallenge || undefined,
      codeChallengeMethod: params.codeChallengeMethod || undefined,
      scope: params.scope || "mcp:tools",
      forgeToken: linkedForgeToken,
      createdAt: Date.now(),
    };

    await kvPutJson(env, `oauth:code:${code}`, codeRecord, CODE_TTL_SECONDS);

    const redirect = new URL(params.redirectUri);
    redirect.searchParams.set("code", code);
    if (params.state) {
      redirect.searchParams.set("state", params.state);
    }

    return new Response(null, {
      status: 302,
      headers: {
        Location: redirect.toString(),
        "Cache-Control": "no-store",
      },
    });
  }

  return jsonResponse({ error: "invalid_request", error_description: "Use GET or POST." }, 405);
}

async function parseTokenParams(request: Request): Promise<Record<string, string>> {
  const contentType = request.headers.get("content-type")?.toLowerCase() ?? "";
  const raw = await request.text();
  if (contentType.includes("application/json")) {
    try {
      const parsed = JSON.parse(raw) as Record<string, unknown>;
      const out: Record<string, string> = {};
      for (const [k, v] of Object.entries(parsed)) {
        if (typeof v === "string") out[k] = v;
      }
      return out;
    } catch {
      return {};
    }
  }
  const params = new URLSearchParams(raw);
  const out: Record<string, string> = {};
  params.forEach((v, k) => {
    out[k] = v;
  });
  return out;
}

export async function handleOAuthToken(request: Request, env: Env): Promise<Response> {
  if (request.method !== "POST") {
    return jsonResponse({ error: "invalid_request", error_description: "Use POST." }, 405);
  }

  const params = await parseTokenParams(request);
  const grantType = params.grant_type;

  if (grantType === "authorization_code") {
    const code = params.code;
    if (!code) {
      return jsonResponse({ error: "invalid_request", error_description: "Missing code." }, 400);
    }

    const record = await kvGetJson<OAuthCodeRecord>(env, `oauth:code:${code}`);
    if (!record) {
      return jsonResponse(
        { error: "invalid_grant", error_description: "Authorization code is invalid or expired." },
        400
      );
    }
    await kvDelete(env, `oauth:code:${code}`);

    if (params.redirect_uri && params.redirect_uri !== record.redirectUri) {
      return jsonResponse(
        { error: "invalid_grant", error_description: "redirect_uri mismatch." },
        400
      );
    }
    if (params.client_id && params.client_id !== record.clientId) {
      return jsonResponse(
        { error: "invalid_grant", error_description: "client_id mismatch." },
        400
      );
    }

    if (record.codeChallenge) {
      const verifier = params.code_verifier;
      if (!verifier) {
        return jsonResponse(
          { error: "invalid_grant", error_description: "Missing code_verifier." },
          400
        );
      }
      const computed =
        record.codeChallengeMethod === "plain"
          ? verifier
          : await sha256Base64Url(verifier);
      if (computed !== record.codeChallenge) {
        return jsonResponse(
          { error: "invalid_grant", error_description: "PKCE verification failed." },
          400
        );
      }
    }

    const accessToken = randomToken(OAUTH_ACCESS_PREFIX, 28);
    const refreshToken = randomToken(OAUTH_REFRESH_PREFIX, 28);
    const tokenRecord: OAuthTokenRecord = {
      clientId: record.clientId,
      scope: record.scope,
      forgeToken: record.forgeToken,
      createdAt: Date.now(),
    };

    await kvPutJson(env, `oauth:token:${accessToken}`, tokenRecord, ACCESS_TTL_SECONDS);
    await kvPutJson(env, `oauth:refresh:${refreshToken}`, tokenRecord, REFRESH_TTL_SECONDS);

    return jsonResponse(
      {
        access_token: accessToken,
        token_type: "Bearer",
        expires_in: ACCESS_TTL_SECONDS,
        refresh_token: refreshToken,
        scope: record.scope,
      },
      200,
      { "Cache-Control": "no-store", Pragma: "no-cache" }
    );
  }

  if (grantType === "refresh_token") {
    const refreshToken = params.refresh_token;
    if (!refreshToken) {
      return jsonResponse(
        { error: "invalid_request", error_description: "Missing refresh_token." },
        400
      );
    }

    const record = await kvGetJson<OAuthTokenRecord>(env, `oauth:refresh:${refreshToken}`);
    if (!record) {
      return jsonResponse(
        { error: "invalid_grant", error_description: "Refresh token is invalid or expired." },
        400
      );
    }

    const newAccessToken = randomToken(OAUTH_ACCESS_PREFIX, 28);
    const nextRecord: OAuthTokenRecord = {
      ...record,
      createdAt: Date.now(),
    };
    await kvPutJson(env, `oauth:token:${newAccessToken}`, nextRecord, ACCESS_TTL_SECONDS);

    return jsonResponse(
      {
        access_token: newAccessToken,
        token_type: "Bearer",
        expires_in: ACCESS_TTL_SECONDS,
        refresh_token: refreshToken,
        scope: record.scope,
      },
      200,
      { "Cache-Control": "no-store", Pragma: "no-cache", ...CORS_HEADERS }
    );
  }

  return jsonResponse(
    {
      error: "unsupported_grant_type",
      error_description: "Only authorization_code and refresh_token are supported.",
    },
    400
  );
}
