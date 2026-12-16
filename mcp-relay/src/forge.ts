import type { Env } from "./store";

export const FORGE_PREFIX = "forge_";
export const DEFAULT_FORGE_MCP_URL =
  "https://azyjlkhpdgafuobyxoax.supabase.co/functions/v1/forgegui-mcp";

const FORGE_TIMEOUT_MS = 25_000;
const TOOLS_CACHE_MS = 60_000;
const TOOLS_CACHE_MAX_ENTRIES = 100;

type RpcMessage = {
  jsonrpc?: string;
  id?: string | number | null;
  method?: string;
  params?: Record<string, unknown>;
  result?: Record<string, unknown>;
  error?: { code?: number; message?: string; data?: unknown };
};

export type ForgeTool = Record<string, unknown> & { name: string };

const toolsCache = new Map<string, { at: number; tools: ForgeTool[] }>();

export function getForgeUrl(env: Env): string {
  return env.FORGE_MCP_URL?.trim() || DEFAULT_FORGE_MCP_URL;
}

export function resolveForgeToken(env: Env, userToken?: string | null): string | null {
  const candidate = userToken?.trim() || env.FORGE_MCP_TOKEN?.trim();
  return candidate ? candidate : null;
}

export function forgeEnabled(env: Env, userToken?: string | null): boolean {
  return Boolean(getForgeUrl(env) && resolveForgeToken(env, userToken));
}

export function isForgeToolName(name: unknown): name is string {
  return typeof name === "string" && name.startsWith(FORGE_PREFIX);
}

function forgeHeaders(token: string, sessionId?: string | null): Record<string, string> {
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    Accept: "application/json, text/event-stream",
    Authorization: `Bearer ${token}`,
    "bypass-tunnel-reminder": "true",
    "X-ForgeGUI-Plugin-Version": "1.9.7",
    "X-ForgeGUI-Plugin-Client": "claude-code",
  };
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

// Stateless-friendly: runs initialize -> initialized -> request on every call.
async function forgeRpc(
  env: Env,
  token: string,
  method: string,
  params: Record<string, unknown>
): Promise<Record<string, unknown>> {
  const url = getForgeUrl(env);

  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), FORGE_TIMEOUT_MS);

  const post = (body: object, sessionId?: string | null) =>
    fetch(url, {
      method: "POST",
      headers: forgeHeaders(token, sessionId),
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
        clientInfo: { name: "rostudio-relay", version: "2.1.0" },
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
      fetch(url, { method: "DELETE", headers: forgeHeaders(token, sessionId) }).catch(
        () => undefined
      );
    }
  }
}

export async function verifyForgeKey(
  env: Env,
  apiKey: string
): Promise<{ ok: true; toolCount: number } | { ok: false; error: string }> {
  const token = apiKey.trim();
  if (!token) {
    return { ok: false, error: "Please paste a valid ForgeGUI MCP API key." };
  }
  try {
    const result = await forgeRpc(env, token, "tools/list", {});
    const raw = Array.isArray(result.tools) ? (result.tools as ForgeTool[]) : [];
    return { ok: true, toolCount: raw.length };
  } catch (err) {
    const detail = err instanceof Error ? err.message : "Authentication failed.";
    return { ok: false, error: detail };
  }
}

export async function listForgeTools(
  env: Env,
  userToken?: string | null
): Promise<ForgeTool[]> {
  const token = resolveForgeToken(env, userToken);
  if (!token) return [];

  const cacheKey = `${getForgeUrl(env)}::${token.slice(0, 12)}::${token.length}`;
  const now = Date.now();
  const cached = toolsCache.get(cacheKey);
  if (cached && now - cached.at < TOOLS_CACHE_MS) {
    return cached.tools;
  }

  try {
    const result = await forgeRpc(env, token, "tools/list", {});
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

    if (toolsCache.size >= TOOLS_CACHE_MAX_ENTRIES) {
      const oldest = toolsCache.keys().next().value;
      if (oldest !== undefined) toolsCache.delete(oldest);
    }
    toolsCache.set(cacheKey, { at: now, tools });
    return tools;
  } catch (err) {
    console.error("ForgeGUI tools/list failed:", err);
    return cached?.tools ?? [];
  }
}

export async function callForgeTool(
  env: Env,
  prefixedName: string,
  args: unknown,
  userToken?: string | null
): Promise<Record<string, unknown>> {
  const token = resolveForgeToken(env, userToken);
  if (!token) {
    throw new Error(
      "No ForgeGUI account linked. Reconnect this MCP connector in Claude and enter your ForgeGUI MCP API key."
    );
  }
  return forgeRpc(env, token, "tools/call", {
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
