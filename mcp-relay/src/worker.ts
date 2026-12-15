import {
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
  saveTunnel,
  validateKey,
  validateTunnelUrl,
} from "./store";
import {
  callForgeTool,
  forgeEnabled,
  isForgeToolName,
  listForgeTools,
  mergeToolsIntoBody,
} from "./forge";

const UPSTREAM_TIMEOUT_MS = 55_000;

const CORS_HEADERS: Record<string, string> = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Allow-Methods": "GET, POST, DELETE, OPTIONS",
  "Access-Control-Allow-Headers":
    "Content-Type, Authorization, Accept, Mcp-Session-Id, Last-Event-ID, MCP-Protocol-Version",
  "Access-Control-Expose-Headers":
    "Mcp-Session-Id, Content-Type, MCP-Protocol-Version",
};

function applyCors(headers: Headers): Headers {
  for (const [k, v] of Object.entries(CORS_HEADERS)) {
    headers.set(k, v);
  }
  return headers;
}

function jsonResponse(
  data: unknown,
  status = 200,
  extraHeaders?: Record<string, string>
): Response {
  const headers = applyCors(
    new Headers({
      "Content-Type": "application/json; charset=utf-8",
      ...extraHeaders,
    })
  );
  return new Response(JSON.stringify(data), { status, headers });
}

function isGatewayError(status: number): boolean {
  return status === 502 || status === 503 || status === 504;
}

function extractJsonRpcId(rawBody?: string): string | number | null {
  if (!rawBody) return null;
  try {
    const parsed = JSON.parse(rawBody) as { id?: unknown };
    if (typeof parsed?.id === "string" || typeof parsed?.id === "number") {
      return parsed.id;
    }
  } catch {
    // Ignore non-JSON bodies
  }
  return null;
}

function parseRpcRequest(
  rawBody?: string
): { method?: string; params?: Record<string, unknown> } | null {
  if (!rawBody) return null;
  try {
    const parsed = JSON.parse(rawBody) as { method?: unknown; params?: unknown };
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
    return {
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

async function parseJsonObject(request: Request): Promise<Record<string, unknown>> {
  try {
    const text = await request.text();
    if (!text.trim()) return {};
    const parsed = JSON.parse(text);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : {};
  } catch {
    return {};
  }
}

function handleHome(env: Env): Response {
  const forgeBadge = forgeEnabled(env)
    ? '<span class="pill forge">FORGEGUI MERGED</span>'
    : "";
  const html = `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>RoStudio MCP Relay</title>
  <style>
    body { font-family: system-ui, -apple-system, sans-serif; background: #0f1117; color: #e6edf3; display: grid; place-items: center; min-height: 100vh; margin: 0; }
    .card { max-width: 480px; padding: 28px; border-radius: 14px; background: #161b22; border: 1px solid #30363d; }
    .pill { display: inline-block; padding: 3px 10px; border-radius: 999px; font-size: 12px; font-weight: 600; background: #133929; color: #48c774; margin-bottom: 12px; margin-right: 6px; }
    .pill.forge { background: #1f2a4a; color: #79c0ff; }
    h1 { margin: 0 0 8px; font-size: 20px; }
    p { margin: 0 0 12px; color: #9aa4b2; line-height: 1.5; font-size: 14px; }
    code { background: #0d1117; padding: 2px 6px; border-radius: 6px; font-size: 12px; color: #79c0ff; }
  </style>
</head>
<body>
  <div class="card">
    <span class="pill">CLOUDFLARE WORKERS</span>${forgeBadge}
    <h1>RoStudio MCP Relay</h1>
    <p>Unified HTTPS MCP relay for connecting Claude and ChatGPT to RoStudio Android (with optional ForgeGUI tool merging).</p>
    <p>Claude MCP URL: <code>/api/mcp/&lt;your-connect-code&gt;</code><br/>ChatGPT OpenAPI: <code>/api/gpt/openapi.json</code></p>
  </div>
</body>
</html>`;
  return new Response(html, {
    status: 200,
    headers: { "Content-Type": "text/html; charset=utf-8" },
  });
}

async function handleHealth(request: Request, url: URL, env: Env): Promise<Response> {
  if (request.method !== "GET" && request.method !== "HEAD") {
    return jsonResponse({ ok: false, error: "Method not allowed. Use GET." }, 405);
  }
  const probe = url.searchParams.get("probe") === "1" || url.searchParams.get("probe") === "true";
  const storage = getStorageBackend(env);

  if (!probe) {
    return jsonResponse({
      ok: true,
      runtime: "cloudflare-workers",
      storage,
      kvConfigured: isUsingKv(env),
      tursoConfigured: isUsingTurso(env),
      upstashConfigured: isUsingUpstash(env),
      forgeEnabled: forgeEnabled(env),
    });
  }

  const health = await checkStorageHealth(env);
  return jsonResponse(
    {
      ok: health.ok,
      runtime: "cloudflare-workers",
      storage: health.backend,
      kvConfigured: isUsingKv(env),
      tursoConfigured: isUsingTurso(env),
      upstashConfigured: isUsingUpstash(env),
      forgeEnabled: forgeEnabled(env),
      ...(health.error ? { error: health.error } : {}),
    },
    health.ok ? 200 : 503
  );
}

async function handleRegister(request: Request, url: URL, env: Env): Promise<Response> {
  if (request.method === "POST") {
    const body = await parseJsonObject(request);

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

    const baseUrl = url.origin;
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
    const body = await parseJsonObject(request);
    const rawKey = body.key ?? url.searchParams.get("key");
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
    if (val) upstreamHeaders.set(name, val);
  }

  const incomingAuth = request.headers.get("authorization");
  if (incomingAuth) {
    upstreamHeaders.set("authorization", incomingAuth);
  } else if (record.token) {
    upstreamHeaders.set("authorization", `Bearer ${record.token}`);
  }

  return upstreamHeaders;
}

async function handleMcpProxy(
  request: Request,
  url: URL,
  env: Env,
  rawKey: string
): Promise<Response> {
  if (request.method !== "POST" && request.method !== "GET" && request.method !== "DELETE") {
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
        error: {
          code: -32602,
          message: `Invalid MCP key: ${keyCheck.error}`,
        },
      },
      400
    );
  }

  const rawBody =
    request.method === "GET" || request.method === "HEAD"
      ? undefined
      : await request.text();
  const rpcId = extractJsonRpcId(rawBody);

  // ForgeGUI merge: handled here so it works even if RoStudio is offline.
  const rpcReq =
    forgeEnabled(env) && request.method === "POST" ? parseRpcRequest(rawBody) : null;
  const forgeToolName = rpcReq?.params?.name;

  if (rpcReq?.method === "tools/call" && isForgeToolName(forgeToolName)) {
    try {
      const result = await callForgeTool(env, forgeToolName, rpcReq.params?.arguments);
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

  const shouldMergeForgeTools = rpcReq?.method === "tools/list";

  let record: TunnelRecord | null;
  try {
    record = await getTunnel(env, keyCheck.key);
  } catch (err) {
    const message = err instanceof Error ? err.message : "Relay store error.";
    return jsonResponse(
      {
        jsonrpc: "2.0",
        id: rpcId,
        error: {
          code: -32603,
          message: `MCP relay storage error: ${message}`,
        },
      },
      500
    );
  }

  if (!record) {
    return jsonResponse(
      {
        jsonrpc: "2.0",
        id: rpcId,
        error: {
          code: -32001,
          message:
            "Rustudio is offline. Open Rustudio on your Android device and toggle MCP ON to reconnect.",
        },
      },
      503
    );
  }

  const controller = new AbortController();
  const timeoutHandle = setTimeout(() => controller.abort(), UPSTREAM_TIMEOUT_MS);

  const callUpstream = async (rec: TunnelRecord): Promise<Response> => {
    const targetUrl = buildUpstreamUrl(rec.tunnelUrl, url);
    return fetch(targetUrl, {
      method: request.method,
      headers: buildUpstreamHeaders(request, rec),
      body: rawBody,
      redirect: "follow",
      signal: controller.signal,
    });
  };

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
      throw firstErr instanceof Error ? firstErr : new Error("Upstream tunnel unreachable.");
    }

    const upstreamContentType = upstream.headers.get("content-type")?.toLowerCase() ?? "";
    if (isGatewayError(upstream.status) && !upstreamContentType.includes("application/json")) {
      if (upstream.body) {
        upstream.body.cancel().catch(() => undefined);
      }
      return jsonResponse(
        {
          jsonrpc: "2.0",
          id: rpcId,
          error: {
            code: -32002,
            message: `Rustudio tunnel returned HTTP ${upstream.status}. Keep Rustudio open and toggle MCP OFF/ON if it does not recover automatically.`,
          },
        },
        503
      );
    }

    const respHeaders = applyCors(new Headers());
    const passthroughHeaders = [
      "content-type",
      "mcp-session-id",
      "mcp-protocol-version",
      "allow",
      "www-authenticate",
    ] as const;
    for (const h of passthroughHeaders) {
      const val = upstream.headers.get(h);
      if (val) respHeaders.set(h, val);
    }

    const contentType = upstream.headers.get("content-type");
    const isSse = contentType?.toLowerCase().includes("text/event-stream") ?? false;
    if (isSse) {
      respHeaders.set("Cache-Control", "no-cache, no-transform");
      respHeaders.set("X-Accel-Buffering", "no");
    } else {
      const cacheControl = upstream.headers.get("cache-control");
      if (cacheControl) respHeaders.set("Cache-Control", cacheControl);
    }

    // ForgeGUI merge: buffer RoStudio's tools/list reply and add ForgeGUI's tools to it.
    if (shouldMergeForgeTools && upstream.ok && upstream.body) {
      const originalText = await upstream.text();
      const forgeTools = await listForgeTools(env);
      const merged =
        mergeToolsIntoBody(originalText, contentType ?? "", forgeTools) ?? originalText;
      return new Response(merged, { status: upstream.status, headers: respHeaders });
    }

    return new Response(upstream.body, {
      status: upstream.status,
      headers: respHeaders,
    });
  } catch (err) {
    const detail = err instanceof Error ? err.message : "Upstream tunnel unreachable.";
    return jsonResponse(
      {
        jsonrpc: "2.0",
        id: rpcId,
        error: {
          code: -32002,
          message: `Could not reach your Rustudio device (${detail}). Toggle MCP OFF and ON in Rustudio to refresh the tunnel.`,
        },
      },
      503
    );
  } finally {
    clearTimeout(timeoutHandle);
  }
}

interface JsonRpcResponse {
  jsonrpc?: string;
  id?: string | number | null;
  result?: Record<string, unknown>;
  error?: { code?: number; message?: string; data?: unknown };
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
      // ignore non-JSON SSE lines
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
  rawText?: string;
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
    const rpc = parseSseJsonRpc(text, expectedId ?? 0);
    return {
      status: response.status,
      sessionId: nextSessionId,
      rpc,
      rawText: rpc ? undefined : text.slice(0, 500),
    };
  }
  try {
    const rpc = JSON.parse(text) as JsonRpcResponse;
    return { status: response.status, sessionId: nextSessionId, rpc };
  } catch {
    return {
      status: response.status,
      sessionId: nextSessionId,
      rpc: null,
      rawText: text.slice(0, 500),
    };
  }
}

async function handleGptCall(request: Request, url: URL, env: Env): Promise<Response> {
  if (request.method !== "POST") {
    return jsonResponse({ ok: false, error: "Method not allowed. Use POST." }, 405);
  }

  const body = await parseJsonObject(request);
  const keyCheck = validateKey(body.connectCode);
  if (!keyCheck.ok) {
    return jsonResponse({ ok: false, error: `Invalid connectCode: ${keyCheck.error}` }, 400);
  }

  const inferredAction =
    body.action ?? (url.pathname.includes("/api/gpt/tools") ? "list_tools" : undefined);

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
      clientInfo: { name: "rustudio-gpt-bridge", version: "2.0.0" },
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
          { ok: false, error: listResp.rpc.error.message ?? "MCP tools/list returned an error." },
          502
        );
      }
      if (!listResp.rpc?.result) {
        return jsonResponse(
          {
            ok: false,
            error: `Unexpected response from Rustudio MCP (HTTP ${listResp.status}).`,
          },
          502
        );
      }
      const tools = Array.isArray(listResp.rpc.result.tools)
        ? [...(listResp.rpc.result.tools as Array<Record<string, unknown>>)]
        : [];
      if (forgeEnabled(env)) {
        const forgeTools = await listForgeTools(env);
        const have = new Set(tools.map((t) => t.name));
        for (const ft of forgeTools) {
          if (!have.has(ft.name)) tools.push(ft);
        }
      }
      return jsonResponse({ ok: true, tools });
    }

    const toolName = (body.toolName as string).trim();
    const toolArgs = (body.arguments as Record<string, unknown> | undefined) ?? {};
    const callResp = await sendMcpJsonRpc(
      record.tunnelUrl,
      record.token,
      sessionId,
      {
        jsonrpc: "2.0",
        id: 2,
        method: "tools/call",
        params: { name: toolName, arguments: toolArgs },
      },
      2
    );

    if (callResp.rpc?.error) {
      return jsonResponse(
        {
          ok: false,
          toolName,
          error: callResp.rpc.error.message ?? "MCP tools/call returned an error.",
        },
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

function handleOpenApi(request: Request, url: URL): Response {
  if (request.method !== "GET") {
    return jsonResponse({ ok: false, error: "Method not allowed. Use GET." }, 405);
  }

  const schema = {
    openapi: "3.1.0",
    info: {
      title: "RoStudio Companion",
      version: "2.0.0",
      description:
        "Bridge between ChatGPT Custom GPT Actions and a live RoStudio Android MCP server (with optional ForgeGUI tools) using a Connect Code.",
    },
    servers: [{ url: url.origin, description: "RoStudio MCP Relay (Cloudflare Workers)" }],
    paths: {
      "/api/gpt/tools": {
        post: {
          operationId: "listTools",
          summary: "List available RoStudio + ForgeGUI MCP tools",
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
              description: "RoStudio is offline or unreachable",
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
          summary: "Call a RoStudio or ForgeGUI MCP tool",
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
              description: "RoStudio is offline or unreachable",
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
            connectCode: { type: "string" },
            action: { type: "string", enum: ["list_tools"], default: "list_tools" },
          },
        },
        CallToolRequest: {
          type: "object",
          required: ["connectCode", "action", "toolName"],
          properties: {
            connectCode: { type: "string" },
            action: { type: "string", enum: ["call_tool"], default: "call_tool" },
            toolName: { type: "string" },
            arguments: { type: "object", additionalProperties: true },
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

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    if (request.method === "OPTIONS") {
      return new Response(null, { status: 204, headers: applyCors(new Headers()) });
    }

    const url = new URL(request.url);
    const pathname = url.pathname.replace(/\/+$/, "") || "/";

    if (pathname === "/") {
      return handleHome(env);
    }

    if (pathname === "/api/health" || pathname === "/health") {
      return handleHealth(request, url, env);
    }

    if (pathname === "/api/register") {
      return handleRegister(request, url, env);
    }

    if (pathname === "/api/gpt/openapi.json" || pathname === "/openapi.json") {
      return handleOpenApi(request, url);
    }

    if (pathname === "/api/gpt/call" || pathname === "/api/gpt/tools") {
      return handleGptCall(request, url, env);
    }

    const mcpMatch = pathname.match(/^\/(?:api\/)?mcp\/([^/]+)$/);
    if (mcpMatch) {
      const key = decodeURIComponent(mcpMatch[1]);
      return handleMcpProxy(request, url, env, key);
    }

    return jsonResponse({ ok: false, error: "Not found." }, 404);
  },
};
