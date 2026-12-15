export const FORGE_PREFIX = "forge_";

const FORGE_TIMEOUT_MS = 25_000;
const TOOLS_CACHE_MS = 60_000;

type RpcMessage = {
  jsonrpc?: string;
  id?: string | number | null;
  method?: string;
  params?: Record<string, unknown>;
  result?: Record<string, unknown>;
  error?: { code?: number; message?: string; data?: unknown };
};

export type ForgeTool = Record<string, unknown> & { name: string };

let toolsCache: { at: number; tools: ForgeTool[] } | null = null;

export function forgeEnabled(): boolean {
  return Boolean(process.env.FORGE_MCP_URL);
}

export function isForgeToolName(name: unknown): name is string {
  return typeof name === "string" && name.startsWith(FORGE_PREFIX);
}

function forgeHeaders(sessionId?: string | null): Record<string, string> {
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    Accept: "application/json, text/event-stream",
    "bypass-tunnel-reminder": "true",
  };
  const token = process.env.FORGE_MCP_TOKEN;
  if (token) headers.Authorization = `Bearer ${token}`;
  if (sessionId) headers["Mcp-Session-Id"] = sessionId;
  return headers;
}

function parseRpcText(text: string, contentType: string): RpcMessage | null {
  const trimmed = text.trim();
  if (!trimmed) return null;

  if (contentType.toLowerCase().includes("text/event-stream")) {
    let found: RpcMessage | null = null;
    for (const block of trimmed.split(/\r?\n\r?\n/)) {
      const data = block
        .split(/\r?\n/)
        .filter((l) => l.startsWith("data:"))
        .map((l) => l.slice(5).trimStart())
        .join("\n");
      if (!data) continue;
      try {
        const msg = JSON.parse(data) as RpcMessage;
        if (msg.result !== undefined || msg.error !== undefined) found = msg;
      } catch {
        // ignore non-JSON events
      }
    }
    return found;
  }

  return JSON.parse(trimmed) as RpcMessage;
}

// Stateless-friendly: runs initialize -> initialized -> request on every call,
// because Vercel serverless instances can't hold a session between requests.
async function forgeRpc(
  method: string,
  params: Record<string, unknown>
): Promise<Record<string, unknown>> {
  const url = process.env.FORGE_MCP_URL;
  if (!url) throw new Error("FORGE_MCP_URL is not set.");

  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), FORGE_TIMEOUT_MS);

  const post = (body: object, sessionId?: string | null) =>
    fetch(url, {
      method: "POST",
      headers: forgeHeaders(sessionId),
      body: JSON.stringify(body),
      signal: controller.signal,
    });

  let sessionId: string | null = null;
  try {
    const initRes = await post({
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: {
        protocolVersion: "2025-03-26",
        capabilities: {},
        clientInfo: { name: "rostudio-relay", version: "1.0.0" },
      },
    });
    if (!initRes.ok) {
      throw new Error(`ForgeGUI MCP initialize failed (HTTP ${initRes.status}).`);
    }
    sessionId = initRes.headers.get("mcp-session-id");
    const initMsg = parseRpcText(
      await initRes.text(),
      initRes.headers.get("content-type") ?? ""
    );
    if (initMsg?.error) {
      throw new Error(initMsg.error.message ?? "ForgeGUI MCP initialize error.");
    }

    const note = await post(
      { jsonrpc: "2.0", method: "notifications/initialized" },
      sessionId
    );
    await note.text().catch(() => "");

    const res = await post({ jsonrpc: "2.0", id: 2, method, params }, sessionId);
    if (!res.ok) {
      throw new Error(`ForgeGUI MCP ${method} failed (HTTP ${res.status}).`);
    }
    const msg = parseRpcText(await res.text(), res.headers.get("content-type") ?? "");
    if (!msg) throw new Error(`ForgeGUI MCP ${method} returned an empty response.`);
    if (msg.error) throw new Error(msg.error.message ?? "ForgeGUI MCP error.");
    return msg.result ?? {};
  } finally {
    clearTimeout(timer);
    if (sessionId) {
      fetch(url, { method: "DELETE", headers: forgeHeaders(sessionId) }).catch(
        () => undefined
      );
    }
  }
}

export async function listForgeTools(): Promise<ForgeTool[]> {
  const now = Date.now();
  if (toolsCache && now - toolsCache.at < TOOLS_CACHE_MS) {
    return toolsCache.tools;
  }
  try {
    const result = await forgeRpc("tools/list", {});
    const raw = Array.isArray(result.tools) ? (result.tools as ForgeTool[]) : [];
    const tools = raw
      .filter((t) => t && typeof t.name === "string")
      .map((t) => ({
        ...t,
        name: FORGE_PREFIX + t.name,
        description: `[ForgeGUI] ${
          typeof t.description === "string" ? t.description : ""
        }`.trim(),
      }));
    toolsCache = { at: now, tools };
    return tools;
  } catch (err) {
    console.error("ForgeGUI tools/list failed:", err);
    return toolsCache?.tools ?? [];
  }
}

export async function callForgeTool(
  prefixedName: string,
  args: unknown
): Promise<Record<string, unknown>> {
  return forgeRpc("tools/call", {
    name: prefixedName.slice(FORGE_PREFIX.length),
    arguments: args && typeof args === "object" ? args : {},
  });
}

// Adds ForgeGUI tools into RoStudio's tools/list response (JSON or SSE).
// Returns null if nothing could be merged, so the caller keeps the original body.
export function mergeToolsIntoBody(
  text: string,
  contentType: string,
  extra: ForgeTool[]
): string | null {
  if (extra.length === 0) return null;

  const inject = (msg: RpcMessage): boolean => {
    const tools = msg.result?.tools;
    if (!Array.isArray(tools)) return false;
    const have = new Set(tools.map((t) => (t as { name?: unknown }).name));
    for (const t of extra) {
      if (!have.has(t.name)) tools.push(t);
    }
    return true;
  };

  if (contentType.toLowerCase().includes("text/event-stream")) {
    let changed = false;
    const blocks = text.split(/\r?\n\r?\n/).map((block) => {
      const lines = block.split(/\r?\n/);
      const dataLines = lines.filter((l) => l.startsWith("data:"));
      if (dataLines.length === 0) return block;
      try {
        const msg = JSON.parse(
          dataLines.map((l) => l.slice(5).trimStart()).join("\n")
        ) as RpcMessage;
        if (!inject(msg)) return block;
        changed = true;
        const others = lines.filter((l) => !l.startsWith("data:"));
        return [...others, `data: ${JSON.stringify(msg)}`].join("\n");
      } catch {
        return block;
      }
    });
    return changed ? blocks.join("\n\n") : null;
  }

  try {
    const msg = JSON.parse(text) as RpcMessage;
    return inject(msg) ? JSON.stringify(msg) : null;
  } catch {
    return null;
  }
}
