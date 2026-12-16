import {
  CORS_HEADERS,
  type Env,
  TTL_SECONDS,
  type TunnelRecord,
  checkStorageHealth,
  deleteTunnel,
  getStorageBackend,
  getTunnel,
  invalidateCachedTunnel,
  isUsingKv,
  isUsingTurso,
  isUsingUpstash,
  jsonResponse,
  saveTunnel,
  validateKey,
  validateTunnelUrl,
} from "./store";
import {
  callForgeTool,
  forgeEnabled,
  getForgeUrl,
  isForgeToolName,
  listForgeTools,
  mergeToolsIntoBody,
} from "./forge";
import {
  OAUTH_ACCESS_PREFIX,
  handleAuthServerMetadata,
  handleOAuthAuthorize,
  handleOAuthRegister,
  handleOAuthToken,
  handleProtectedResourceMetadata,
  unauthorizedMcpResponse,
  verifyOAuthRequest,
} from "./oauth";

const UPSTREAM_TIMEOUT_MS = 55_000;

const INDEX_HTML = `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Ro-Studio + ForgeGUI MCP Relay</title>
  <style>
    body { font-family: system-ui, -apple-system, sans-serif; background: #0f1117; color: #e6edf3; display: grid; place-items: center; min-height: 100vh; margin: 0; }
    .card { max-width: 480px; padding: 28px; border-radius: 14px; background: #161b22; border: 1px solid #30363d; }
    .pill { display: inline-block; padding: 3px 10px; border-radius: 999px; font-size: 12px; font-weight: 600; background: #133929; color: #48c774; margin-bottom: 12px; }
    h1 { margin: 0 0 8px; font-size: 20px; }
    p { margin: 0 0 12px; color: #9aa4b2; line-height: 1.5; font-size: 14px; }
    code { background: #0d1117; padding: 2px 6px; border-radius: 6px; font-size: 12px; color: #79c0ff; }
  </style>
</head>
<body>
  <div class="card">
    <span class="pill">CLOUDFLARE WORKERS · OAUTH READY</span>
    <h1>Ro-Studio + ForgeGUI MCP Relay</h1>
    <p>Unified HTTPS relay for connecting Claude and ChatGPT to Ro-Studio Android with per-user ForgeGUI account linking via MCP OAuth.</p>
    <p>Claude MCP URL: <code>/api/mcp/&lt;your-connect-code&gt;</code><br/>ChatGPT OpenAPI: <code>/api/gpt/openapi.json</code></p>
  </div>
</body>
</html>`;

interface JsonRpcResponse {
  jsonrpc?: string;
  id?: string | number | null;
  result?: Record<string, unknown>;
  error?: { code?: number; message?: string; data?: unknown };
}

function isGatewayError(status: number): boolean {
  return status === 502 || status === 503 || status === 504;
}

function extractJsonRpcId(rawText?: string): string | number | null {
  if (!rawText) return null;
  try {
    const parsed = JSON.parse(rawText) as { id?: unknown };
    if (typeof parsed?.id === "string" || typeof parsed?.id === "number") {
      return parsed.id;
    }
  } catch {
    // ignore non-JSON bodies
  }
  return null;
}

function parseRpcRequest(
  rawText?: string
): { id?: string | number | null; method?: string; params?: Record<string, unknown> } | null {
  if (!rawText) return null;
  try {
    const parsed = JSON.parse(rawText) as {
      id?: unknown;
      method?: unknown;
      params?: unknown;
    };
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
    const id =
      typeof parsed.id === "string" || typeof parsed.id === "number"
        ? parsed.id
        : undefined;
    return {
      id,
      method: typeof parsed.method === "string" ? parsed.method : undefined,
      params:
        parsed.params && typeof parsed.params === "object"
          ? (parsed.params as Record<string, unknown>)
          : undefined,
    };
  } catch {
    return null;
  }
}

async function handleOfflineMcpFallback(
  request: Request,
  env: Env,
  key: string,
  userForgeToken: string | null,
  rpcReq: { id?: string | number | null; method?: string; params?: Record<string, unknown> } | null,
  rpcId: string | number | null,
  offlineReason: string
): Promise<Response> {
  if (request.method === "DELETE") {
    return new Response(null, { status: 204, headers: CORS_HEADERS });
  }

  if (request.method === "GET") {
    return jsonResponse(
      {
        jsonrpc: "2.0",
        id: null,
        error: { code: -32000, message: "SSE stream unavailable while Ro-Studio is offline." },
      },
      405,
      { Allow: "POST, DELETE, OPTIONS" }
    );
  }

  const method = rpcReq?.method;

  if (method && method.startsWith("notifications/")) {
    return new Response(null, { status: 202, headers: CORS_HEADERS });
  }

  if (method === "initialize") {
    const requestedVersion =
      typeof rpcReq?.params?.protocolVersion === "string"
        ? rpcReq.params.protocolVersion
        : "2025-03-26";
    return jsonResponse(
      {
        jsonrpc: "2.0",
        id: rpcId,
        result: {
          protocolVersion: requestedVersion,
          capabilities: {
            tools: { listChanged: true },
          },
          serverInfo: {
            name: "rostudio-forgegui-relay",
            version: "2.1.0",
          },
          instructions: forgeEnabled(env, userForgeToken)
            ? "Ro-Studio Android is currently offline. Your linked ForgeGUI tools (forge_*) are available now; open Ro-Studio Android and toggle MCP ON to unlock live Studio tools."
            : "Ro-Studio Android is currently offline. Open Ro-Studio Android and toggle MCP ON to use Studio tools.",
        },
      },
      200,
      {
        "Mcp-Session-Id": `offline-${key.slice(0, 16)}`,
        "MCP-Protocol-Version": requestedVersion,
      }
    );
  }

  if (method === "ping") {
    return jsonResponse({ jsonrpc: "2.0", id: rpcId, result: {} }, 200);
  }

  if (method === "tools/list") {
    const forgeTools = forgeEnabled(env, userForgeToken)
      ? await listForgeTools(env, userForgeToken)
      : [];
    return jsonResponse(
      {
        jsonrpc: "2.0",
        id: rpcId,
        result: { tools: forgeTools },
      },
      200
    );
  }

  if (method === "resources/list") {
    return jsonResponse({ jsonrpc: "2.0", id: rpcId, result: { resources: [] } }, 200);
  }

  if (method === "prompts/list") {
    return jsonResponse({ jsonrpc: "2.0", id: rpcId, result: { prompts: [] } }, 200);
  }

  if (method === "tools/call") {
    return jsonResponse(
      {
        jsonrpc: "2.0",
        id: rpcId,
        result: {
          isError: true,
          content: [{ type: "text", text: offlineReason }],
        },
      },
      200
    );
  }

  return jsonResponse(
    {
      jsonrpc: "2.0",
      id: rpcId,
      error: { code: -32001, message: offlineReason },
    },
    503
  );
}

async function handleHealth(request: Request, env: Env): Promise<Response> {
  if (request.method !== "GET" && request.method !== "HEAD") {
    return jsonResponse({ ok: false, error: "Method not allowed. Use GET." }, 405);
  }
  const url = new URL(request.url);
  const probe = url.searchParams.get("probe") === "1" || url.searchParams.get("probe") === "true";
  const storage = getStorageBackend(env);

  if (!probe) {
    return jsonResponse({
      ok: true,
      runtime: "cloudflare-workers",
      oauthEnabled: true,
      storage,
      kvConfigured: isUsingKv(env),
      tursoConfigured: isUsingTurso(env),
      upstashConfigured: isUsingUpstash(env),
      forgeUrl: getForgeUrl(env),
      forgeGlobalTokenConfigured: Boolean(env.FORGE_MCP_TOKEN?.trim()),
    });
  }

  const health = await checkStorageHealth(env);
  return jsonResponse(
    {
      ok: health.ok,
      runtime: "cloudflare-workers",
      oauthEnabled: true,
      storage: health.backend,
      kvConfigured: isUsingKv(env),
      tursoConfigured: isUsingTurso(env),
      upstashConfigured: isUsingUpstash(env),
      forgeUrl: getForgeUrl(env),
      forgeGlobalTokenConfigured: Boolean(env.FORGE_MCP_TOKEN?.trim()),
      ...(health.error ? { error: health.error } : {}),
    },
    health.ok ? 200 : 503
  );
}

async function handleRegister(request: Request, env: Env): Promise<Response> {
  const url = new URL(request.url);
  const baseUrl = url.origin;

  if (request.method === "POST") {
    let body: { key?: unknown; tunnelUrl?: unknown; token?: unknown } = {};
    try {
      body = (await request.json()) as typeof body;
    } catch {
      body = {};
    }

    const keyCheck = validateKey(body.key);
    if (!keyCheck.ok) {
      return jsonResponse({ ok: false, error: keyCheck.error }, 400);
    }

    const urlCheck = validateTunnelUrl(body.tunnelUrl);
    if (!urlCheck.ok) {
      return jsonResponse({ ok: false, error: urlCheck.error }, 400);
    }

    let token: string | undefined;
    if (body.token !== undefined && body.token !== null && body.token !== "") {
      if (typeof body.token !== "string" || body.token.trim().length > 512) {
        return jsonResponse(
          { ok: false, error: "token must be a string up to 512 characters." },
          400
        );
      }
      token = body.token.trim();
    }

    try {
      await saveTunnel(env, keyCheck.key, {
        tunnelUrl: urlCheck.tunnelUrl,
        token,
        updatedAt: Date.now(),
      });
    } catch (err) {
      const message = err instanceof Error ? err.message : "Failed to save tunnel.";
      return jsonResponse({ ok: false, error: message }, 500);
    }

    return jsonResponse({
      ok: true,
      permanentMcpUrl: `${baseUrl}/api/mcp/${keyCheck.key}`,
      gptEndpoint: `${baseUrl}/api/gpt/call`,
      gptOpenApiUrl: `${baseUrl}/api/gpt/openapi.json`,
      storage: getStorageBackend(env),
      ttlSeconds: TTL_SECONDS,
    });
  }

  if (request.method === "DELETE") {
    let body: { key?: unknown } = {};
    try {
      body = (await request.json()) as typeof body;
    } catch {
      body = {};
    }
    const rawKey = body.key ?? url.searchParams.get("key") ?? undefined;
    const keyCheck = validateKey(rawKey);
    if (!keyCheck.ok) {
      return jsonResponse({ ok: false, error: keyCheck.error }, 400);
    }

    try {
      const deleted = await deleteTunnel(env, keyCheck.key);
      return jsonResponse({ ok: true, deleted });
    } catch (err) {
      const message = err instanceof Error ? err.message : "Failed to delete tunnel.";
      return jsonResponse({ ok: false, error: message }, 500);
    }
  }

  return jsonResponse({ ok: false, error: "Method not allowed. Use POST or DELETE." }, 405);
}

function buildUpstreamUrl(tunnelUrl: string, incomingUrl: URL): string {
  const upstream = new URL(tunnelUrl);
  incomingUrl.searchParams.forEach((value, param) => {
    if (param !== "key") {
      upstream.searchParams.append(param, value);
    }
  });
  return upstream.toString();
}

function buildUpstreamHeaders(request: Request, record: TunnelRecord): Headers {
  const upstreamHeaders = new Headers();
  upstreamHeaders.set("bypass-tunnel-reminder", "true");

  const forwardHeaderNames = [
    "content-type",
    "accept",
    "mcp-session-id",
    "last-event-id",
    "mcp-protocol-version",
  ] as const;

  for (const name of forwardHeaderNames) {
    const val = request.headers.get(name);
    if (val) {
      if (name === "mcp-session-id" && val.startsWith("offline-")) continue;
      upstreamHeaders.set(name, val);
    }
  }

  // Never leak relay OAuth tokens to the local Ro-Studio phone tunnel; use the tunnel's own token.
  const incomingAuth = request.headers.get("authorization");
  const isRelayOAuth =
    incomingAuth !== null &&
    incomingAuth.toLowerCase().startsWith(`bearer ${OAUTH_ACCESS_PREFIX}`);

  if (incomingAuth && !isRelayOAuth) {
    upstreamHeaders.set("authorization", incomingAuth);
  } else if (record.token) {
    upstreamHeaders.set("authorization", `Bearer ${record.token}`);
  }

  return upstreamHeaders;
}

async function handleMcpProxy(
  request: Request,
  env: Env,
  rawKey: string
): Promise<Response> {
  if (
    request.method !== "POST" &&
    request.method !== "GET" &&
    request.method !== "DELETE"
  ) {
    return jsonResponse(
      {
        jsonrpc: "2.0",
        id: null,
        error: {
          code: -32600,
          message: "Method not allowed. MCP endpoint accepts POST, GET, DELETE, or OPTIONS.",
        },
      },
      405
    );
  }

  const keyCheck = validateKey(rawKey);
  if (!keyCheck.ok) {
    return jsonResponse(
      {
        jsonrpc: "2.0",
        id: null,
        error: { code: -32602, message: `Invalid MCP key: ${keyCheck.error}` },
      },
      400
    );
  }

  // Require MCP OAuth login so each user links their own ForgeGUI account via Claude's Connect flow.
  const oauthSession = await verifyOAuthRequest(request, env);
  if (!oauthSession) {
    return unauthorizedMcpResponse(request);
  }
  const userForgeToken = oauthSession.forgeToken;

  const hasBody = request.method !== "GET";
  const rawBodyText = hasBody ? await request.text() : undefined;
  const rpcId = extractJsonRpcId(rawBodyText);
  const rpcReq = request.method === "POST" ? parseRpcRequest(rawBodyText) : null;

  // ForgeGUI merge: handled here so ForgeGUI tools work even if Ro-Studio is offline.
  const forgeToolName = rpcReq?.params?.name;
  if (
    forgeEnabled(env, userForgeToken) &&
    rpcReq?.method === "tools/call" &&
    isForgeToolName(forgeToolName)
  ) {
    try {
      const result = await callForgeTool(
        env,
        forgeToolName,
        rpcReq.params?.arguments,
        userForgeToken
      );
      return jsonResponse({ jsonrpc: "2.0", id: rpcId, result }, 200);
    } catch (err) {
      const detail = err instanceof Error ? err.message : "ForgeGUI call failed.";
      return jsonResponse(
        {
          jsonrpc: "2.0",
          id: rpcId,
          result: {
            isError: true,
            content: [{ type: "text", text: `ForgeGUI error: ${detail}` }],
          },
        },
        200
      );
    }
  }

  const shouldMergeForgeTools =
    forgeEnabled(env, userForgeToken) && rpcReq?.method === "tools/list";

  let record: TunnelRecord | null;
  try {
    record = await getTunnel(env, keyCheck.key);
  } catch (err) {
    const message = err instanceof Error ? err.message : "Relay store error.";
    return jsonResponse(
      {
        jsonrpc: "2.0",
        id: rpcId,
        error: { code: -32603, message: `MCP relay storage error: ${message}` },
      },
      500
    );
  }

  if (!record) {
    return handleOfflineMcpFallback(
      request,
      env,
      keyCheck.key,
      userForgeToken,
      rpcReq,
      rpcId,
      "Ro-Studio is offline. Open Ro-Studio on your Android device and toggle MCP ON to use Studio tools."
    );
  }

  const incomingUrl = new URL(request.url);
  const controller = new AbortController();
  const timeoutHandle = setTimeout(() => controller.abort(), UPSTREAM_TIMEOUT_MS);

  const callUpstream = (rec: TunnelRecord): Promise<Response> =>
    fetch(buildUpstreamUrl(rec.tunnelUrl, incomingUrl), {
      method: request.method,
      headers: buildUpstreamHeaders(request, rec),
      body: rawBodyText,
      redirect: "follow",
      signal: controller.signal,
    });

  try {
    let upstream: Response | null = null;
    let firstErr: unknown = null;
    try {
      upstream = await callUpstream(record);
    } catch (err) {
      firstErr = err;
    }

    if ((!upstream || isGatewayError(upstream.status)) && !controller.signal.aborted) {
      invalidateCachedTunnel(keyCheck.key);
      const freshRecord = await getTunnel(env, keyCheck.key, { bypassCache: true }).catch(
        () => null
      );
      if (
        freshRecord &&
        (freshRecord.tunnelUrl !== record.tunnelUrl || freshRecord.token !== record.token)
      ) {
        if (upstream?.body) {
          upstream.body.cancel().catch(() => undefined);
        }
        record = freshRecord;
        firstErr = null;
        upstream = await callUpstream(record);
      }
    }

    if (!upstream) {
      const detail = firstErr instanceof Error ? firstErr.message : "Upstream tunnel unreachable.";
      return handleOfflineMcpFallback(
        request,
        env,
        keyCheck.key,
        userForgeToken,
        rpcReq,
        rpcId,
        `Could not reach your Ro-Studio device (${detail}). Toggle MCP OFF and ON in Ro-Studio to refresh the tunnel.`
      );
    }

    const upstreamContentType = upstream.headers.get("content-type")?.toLowerCase() ?? "";
    if (isGatewayError(upstream.status) && !upstreamContentType.includes("application/json")) {
      if (upstream.body) {
        upstream.body.cancel().catch(() => undefined);
      }
      return handleOfflineMcpFallback(
        request,
        env,
        keyCheck.key,
        userForgeToken,
        rpcReq,
        rpcId,
        `Ro-Studio tunnel returned HTTP ${upstream.status}. Keep Ro-Studio open and toggle MCP OFF/ON if it does not recover automatically.`
      );
    }

    const outHeaders = new Headers(CORS_HEADERS);
    const copyHeaders = [
      "content-type",
      "mcp-session-id",
      "mcp-protocol-version",
      "allow",
      "www-authenticate",
    ] as const;

    for (const h of copyHeaders) {
      const val = upstream.headers.get(h);
      if (val) outHeaders.set(h, val);
    }

    const contentType = upstream.headers.get("content-type") ?? "";
    const isSse = contentType.toLowerCase().includes("text/event-stream");
    if (isSse) {
      outHeaders.set("Cache-Control", "no-cache, no-transform");
      outHeaders.set("X-Accel-Buffering", "no");
    } else {
      const cacheControl = upstream.headers.get("cache-control");
      if (cacheControl) outHeaders.set("Cache-Control", cacheControl);
    }

    // ForgeGUI merge: buffer Ro-Studio's tools/list reply and append the user's ForgeGUI tools.
    if (shouldMergeForgeTools && upstream.ok && upstream.body) {
      const originalText = await upstream.text();
      const forgeTools = await listForgeTools(env, userForgeToken);
      const merged = mergeToolsIntoBody(originalText, contentType, forgeTools) ?? originalText;
      return new Response(merged, { status: upstream.status, headers: outHeaders });
    }

    return new Response(upstream.body, { status: upstream.status, headers: outHeaders });
  } catch (err) {
    const detail = err instanceof Error ? err.message : "Upstream tunnel unreachable.";
    return handleOfflineMcpFallback(
      request,
      env,
      keyCheck.key,
      userForgeToken,
      rpcReq,
      rpcId,
      `Could not reach your Ro-Studio device (${detail}). Toggle MCP OFF and ON in Ro-Studio to refresh the tunnel.`
    );
  } finally {
    clearTimeout(timeoutHandle);
  }
}

function handleOpenApi(request: Request): Response {
  if (request.method !== "GET") {
    return jsonResponse({ ok: false, error: "Method not allowed. Use GET." }, 405);
  }

  const baseUrl = new URL(request.url).origin;
  const schema = {
    openapi: "3.1.0",
    info: {
      title: "Ro-Studio Companion",
      version: "2.1.0",
      description:
        "Bridge between ChatGPT Custom GPT Actions and a live Ro-Studio Android + ForgeGUI MCP server using a user's Connect Code.",
    },
    servers: [{ url: baseUrl, description: "Ro-Studio MCP Relay (Cloudflare Workers)" }],
    paths: {
      "/api/gpt/tools": {
        post: {
          operationId: "listTools",
          summary: "List available Ro-Studio & ForgeGUI MCP tools",
          requestBody: {
            required: true,
            content: {
              "application/json": {
                schema: { $ref: "#/components/schemas/ListToolsRequest" },
              },
            },
          },
          responses: {
            "200": {
              description: "List of available MCP tools",
              content: {
                "application/json": {
                  schema: { $ref: "#/components/schemas/ListToolsResponse" },
                },
              },
            },
            "503": {
              description: "Ro-Studio is offline or unreachable",
              content: {
                "application/json": {
                  schema: { $ref: "#/components/schemas/ErrorResponse" },
                },
              },
            },
          },
        },
      },
      "/api/gpt/call": {
        post: {
          operationId: "callTool",
          summary: "Call a Ro-Studio or ForgeGUI MCP tool",
          requestBody: {
            required: true,
            content: {
              "application/json": {
                schema: { $ref: "#/components/schemas/CallToolRequest" },
              },
            },
          },
          responses: {
            "200": {
              description: "Tool execution result",
              content: {
                "application/json": {
                  schema: { $ref: "#/components/schemas/CallToolResponse" },
                },
              },
            },
            "503": {
              description: "Ro-Studio is offline or unreachable",
              content: {
                "application/json": {
                  schema: { $ref: "#/components/schemas/ErrorResponse" },
                },
              },
            },
          },
        },
      },
    },
    components: {
      schemas: {
        ListToolsRequest: {
          type: "object",
          required: ["connectCode", "action"],
          properties: {
            connectCode: {
              type: "string",
              description: "The user's 32-128 character Ro-Studio Connect Code.",
            },
            action: {
              type: "string",
              enum: ["list_tools"],
              default: "list_tools",
            },
          },
        },
        CallToolRequest: {
          type: "object",
          required: ["connectCode", "action", "toolName"],
          properties: {
            connectCode: {
              type: "string",
              description: "The user's 32-128 character Ro-Studio Connect Code.",
            },
            action: {
              type: "string",
              enum: ["call_tool"],
              default: "call_tool",
            },
            toolName: {
              type: "string",
              description: "Exact name of the MCP tool returned by listTools.",
            },
            arguments: {
              type: "object",
              additionalProperties: true,
            },
          },
        },
        ListToolsResponse: {
          type: "object",
          properties: {
            ok: { type: "boolean" },
            tools: { type: "array", items: { type: "object", additionalProperties: true } },
          },
        },
        CallToolResponse: {
          type: "object",
          properties: {
            ok: { type: "boolean" },
            toolName: { type: "string" },
            isError: { type: "boolean" },
            content: { type: "array", items: { type: "object", additionalProperties: true } },
            structuredContent: { type: "object", additionalProperties: true },
          },
        },
        ErrorResponse: {
          type: "object",
          properties: {
            ok: { type: "boolean" },
            error: { type: "string" },
          },
        },
      },
    },
  };

  return jsonResponse(schema, 200, { "Cache-Control": "public, max-age=60" });
}

function parseSseJsonRpc(sseText: string, expectedId: number): JsonRpcResponse | null {
  const lines = sseText.split(/\r?\n/);
  let dataBuffer: string[] = [];
  let lastParsed: JsonRpcResponse | null = null;

  const flushEvent = (): JsonRpcResponse | null => {
    if (dataBuffer.length === 0) return null;
    const payload = dataBuffer.join("\n").trim();
    dataBuffer = [];
    if (!payload) return null;
    try {
      const parsed = JSON.parse(payload) as JsonRpcResponse;
      lastParsed = parsed;
      if (parsed.id === expectedId) return parsed;
    } catch {
      // ignore non-JSON frames
    }
    return null;
  };

  for (const line of lines) {
    if (line.startsWith("data:")) {
      dataBuffer.push(line.slice(5).trimStart());
    } else if (line.trim() === "") {
      const match = flushEvent();
      if (match) return match;
    }
  }
  return flushEvent() ?? lastParsed;
}

async function sendMcpJsonRpc(
  tunnelUrl: string,
  token: string | undefined,
  sessionId: string | undefined,
  payload: Record<string, unknown>,
  expectedId?: number
): Promise<{
  status: number;
  sessionId?: string;
  rpc: JsonRpcResponse | null;
}> {
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    Accept: "application/json, text/event-stream",
    "bypass-tunnel-reminder": "true",
  };
  if (token) headers.Authorization = `Bearer ${token}`;
  if (sessionId) headers["Mcp-Session-Id"] = sessionId;

  const response = await fetch(tunnelUrl, {
    method: "POST",
    headers,
    body: JSON.stringify(payload),
    redirect: "follow",
  });

  const nextSessionId = response.headers.get("mcp-session-id") ?? sessionId;
  const contentType = response.headers.get("content-type")?.toLowerCase() ?? "";
  const text = await response.text();

  if (!text.trim()) {
    return { status: response.status, sessionId: nextSessionId, rpc: null };
  }
  if (contentType.includes("text/event-stream")) {
    return {
      status: response.status,
      sessionId: nextSessionId,
      rpc: parseSseJsonRpc(text, expectedId ?? 0),
    };
  }
  try {
    return {
      status: response.status,
      sessionId: nextSessionId,
      rpc: JSON.parse(text) as JsonRpcResponse,
    };
  } catch {
    return { status: response.status, sessionId: nextSessionId, rpc: null };
  }
}

async function handleGptCall(request: Request, env: Env): Promise<Response> {
  if (request.method !== "POST") {
    return jsonResponse({ ok: false, error: "Method not allowed. Use POST." }, 405);
  }

  let body: {
    connectCode?: unknown;
    action?: unknown;
    toolName?: unknown;
    arguments?: unknown;
  } = {};
  try {
    body = (await request.json()) as typeof body;
  } catch {
    body = {};
  }

  const keyCheck = validateKey(body.connectCode);
  if (!keyCheck.ok) {
    return jsonResponse({ ok: false, error: `Invalid connectCode: ${keyCheck.error}` }, 400);
  }

  const pathname = new URL(request.url).pathname;
  const inferredAction =
    body.action ?? (pathname === "/api/gpt/tools" ? "list_tools" : undefined);

  if (inferredAction !== "list_tools" && inferredAction !== "call_tool") {
    return jsonResponse(
      { ok: false, error: "action must be 'list_tools' or 'call_tool'." },
      400
    );
  }

  if (inferredAction === "call_tool") {
    if (typeof body.toolName !== "string" || !body.toolName.trim()) {
      return jsonResponse(
        { ok: false, error: "toolName is required when action is 'call_tool'." },
        400
      );
    }
    if (
      body.arguments !== undefined &&
      (typeof body.arguments !== "object" ||
        body.arguments === null ||
        Array.isArray(body.arguments))
    ) {
      return jsonResponse(
        { ok: false, error: "arguments must be a JSON object when provided." },
        400
      );
    }

    const toolName = body.toolName.trim();
    if (forgeEnabled(env) && isForgeToolName(toolName)) {
      try {
        const result = await callForgeTool(env, toolName, body.arguments);
        return jsonResponse({
          ok: true,
          toolName,
          isError: Boolean(result.isError),
          content: result.content ?? [],
          ...(result.structuredContent !== undefined
            ? { structuredContent: result.structuredContent }
            : {}),
        });
      } catch (err) {
        const detail = err instanceof Error ? err.message : "ForgeGUI call failed.";
        return jsonResponse({ ok: false, toolName, error: detail }, 502);
      }
    }
  }

  let record: TunnelRecord | null;
  try {
    record = await getTunnel(env, keyCheck.key);
  } catch (err) {
    const message = err instanceof Error ? err.message : "Relay storage error.";
    return jsonResponse({ ok: false, error: message }, 500);
  }

  if (!record) {
    if (inferredAction === "list_tools" && forgeEnabled(env)) {
      const forgeTools = await listForgeTools(env);
      return jsonResponse({ ok: true, tools: forgeTools });
    }
    return jsonResponse(
      {
        ok: false,
        error:
          "Rustudio is offline. Open Rustudio on your Android device and toggle MCP ON, then try again.",
      },
      503
    );
  }

  const initPayload = {
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: {
      protocolVersion: "2025-03-26",
      capabilities: {},
      clientInfo: { name: "rustudio-gpt-bridge", version: "2.1.0" },
    },
  };

  try {
    let initResp: Awaited<ReturnType<typeof sendMcpJsonRpc>> | null = null;
    let firstErr: unknown = null;
    try {
      initResp = await sendMcpJsonRpc(record.tunnelUrl, record.token, undefined, initPayload, 1);
    } catch (err) {
      firstErr = err;
    }

    if (!initResp || isGatewayError(initResp.status)) {
      invalidateCachedTunnel(keyCheck.key);
      const freshRecord = await getTunnel(env, keyCheck.key, { bypassCache: true }).catch(
        () => null
      );
      if (
        freshRecord &&
        (freshRecord.tunnelUrl !== record.tunnelUrl || freshRecord.token !== record.token)
      ) {
        record = freshRecord;
        firstErr = null;
        initResp = await sendMcpJsonRpc(record.tunnelUrl, record.token, undefined, initPayload, 1);
      }
    }

    if (!initResp) {
      throw firstErr instanceof Error ? firstErr : new Error("Upstream request failed.");
    }

    if (initResp.status >= 400 && !initResp.rpc?.result) {
      return jsonResponse(
        {
          ok: false,
          error:
            initResp.rpc?.error?.message ??
            `Rustudio MCP initialize failed with HTTP ${initResp.status}.`,
        },
        502
      );
    }

    const sessionId = initResp.sessionId;
    await sendMcpJsonRpc(record.tunnelUrl, record.token, sessionId, {
      jsonrpc: "2.0",
      method: "notifications/initialized",
    }).catch(() => undefined);

    if (inferredAction === "list_tools") {
      const listResp = await sendMcpJsonRpc(
        record.tunnelUrl,
        record.token,
        sessionId,
        { jsonrpc: "2.0", id: 2, method: "tools/list", params: {} },
        2
      );

      if (listResp.rpc?.error) {
        return jsonResponse(
          { ok: false, error: listResp.rpc.error.message ?? "MCP tools/list error." },
          502
        );
      }
      if (!listResp.rpc?.result) {
        return jsonResponse(
          { ok: false, error: `Unexpected response from Rustudio MCP (HTTP ${listResp.status}).` },
          502
        );
      }

      const studioTools = Array.isArray(listResp.rpc.result.tools)
        ? [...(listResp.rpc.result.tools as Array<Record<string, unknown>>)]
        : [];
      if (forgeEnabled(env)) {
        const forgeTools = await listForgeTools(env);
        const existing = new Set(studioTools.map((t) => t.name));
        for (const ft of forgeTools) {
          if (!existing.has(ft.name)) studioTools.push(ft);
        }
      }

      return jsonResponse({ ok: true, tools: studioTools });
    }

    const toolName = (body.toolName as string).trim();
    const toolArgs = (body.arguments as Record<string, unknown> | undefined) ?? {};
    const callResp = await sendMcpJsonRpc(
      record.tunnelUrl,
      record.token,
      sessionId,
      { jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: toolName, arguments: toolArgs } },
      2
    );

    if (callResp.rpc?.error) {
      return jsonResponse(
        { ok: false, toolName, error: callResp.rpc.error.message ?? "MCP tools/call error." },
        502
      );
    }
    if (!callResp.rpc?.result) {
      return jsonResponse(
        {
          ok: false,
          toolName,
          error: `Unexpected response from Rustudio MCP (HTTP ${callResp.status}).`,
        },
        502
      );
    }

    return jsonResponse({
      ok: true,
      toolName,
      isError: Boolean(callResp.rpc.result.isError),
      content: callResp.rpc.result.content ?? [],
      ...(callResp.rpc.result.structuredContent !== undefined
        ? { structuredContent: callResp.rpc.result.structuredContent }
        : {}),
    });
  } catch (err) {
    const detail = err instanceof Error ? err.message : "Upstream request failed.";
    return jsonResponse(
      {
        ok: false,
        error: `Could not reach your Rustudio device (${detail}). Toggle MCP OFF and ON in Rustudio to reconnect.`,
      },
      503
    );
  }
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    if (request.method === "OPTIONS") {
      return new Response(null, { status: 204, headers: CORS_HEADERS });
    }

    const url = new URL(request.url);
    const pathname = url.pathname.replace(/\/+$/, "") || "/";

    if (pathname === "/") {
      return new Response(INDEX_HTML, {
        status: 200,
        headers: { ...CORS_HEADERS, "Content-Type": "text/html; charset=utf-8" },
      });
    }

    // MCP OAuth 2.1 discovery & login endpoints
    if (
      pathname === "/.well-known/oauth-protected-resource" ||
      pathname.startsWith("/.well-known/oauth-protected-resource/")
    ) {
      return handleProtectedResourceMetadata(request);
    }

    if (
      pathname === "/.well-known/oauth-authorization-server" ||
      pathname === "/.well-known/openid-configuration"
    ) {
      return handleAuthServerMetadata(request);
    }

    if (pathname === "/oauth/register") {
      return handleOAuthRegister(request, env);
    }

    if (pathname === "/oauth/authorize") {
      return handleOAuthAuthorize(request, env);
    }

    if (pathname === "/oauth/token") {
      return handleOAuthToken(request, env);
    }

    if (pathname === "/api/health") {
      return handleHealth(request, env);
    }

    if (pathname === "/api/register") {
      return handleRegister(request, env);
    }

    if (pathname === "/api/gpt/openapi.json" || pathname === "/openapi.json") {
      return handleOpenApi(request);
    }

    if (pathname === "/api/gpt/call" || pathname === "/api/gpt/tools") {
      return handleGptCall(request, env);
    }

    const mcpMatch = pathname.match(/^\/(?:api\/)?mcp\/([^/]+)$/);
    if (mcpMatch) {
      return handleMcpProxy(request, env, decodeURIComponent(mcpMatch[1]));
    }

    return jsonResponse({ ok: false, error: `Not found: ${pathname}` }, 404);
  },
};
