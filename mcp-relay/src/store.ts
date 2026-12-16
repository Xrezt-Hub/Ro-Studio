export interface KVNamespaceLike {
  get(key: string): Promise<string | null>;
  put(key: string, value: string, options?: { expirationTtl?: number }): Promise<void>;
  delete(key: string): Promise<void>;
}

export interface Env {
  TUNNELS?: KVNamespaceLike;
  TURSO_DATABASE_URL?: string;
  TURSO_URL?: string;
  LIBSQL_URL?: string;
  TURSO_AUTH_TOKEN?: string;
  TURSO_TOKEN?: string;
  LIBSQL_AUTH_TOKEN?: string;
  UPSTASH_REDIS_REST_URL?: string;
  UPSTASH_REDIS_REST_TOKEN?: string;
  KV_REST_API_URL?: string;
  KV_REST_API_TOKEN?: string;
  FORGE_MCP_URL?: string;
  FORGE_MCP_TOKEN?: string;
}

export interface TunnelRecord {
  tunnelUrl: string;
  token?: string;
  updatedAt: number;
}

export type StorageBackend = "kv" | "turso" | "upstash" | "memory";

export const TTL_SECONDS = 86_400; // 24 hours
const KEY_PREFIX = "rustudio:mcp:";
const KEY_REGEX = /^[A-Za-z0-9_-]{32,128}$/;
const WARM_CACHE_TTL_MS = 45_000;
const WARM_CACHE_MAX_ENTRIES = 2_000;

interface CachedTunnel {
  record: TunnelRecord;
  cachedAt: number;
}

interface MemoryKvEntry {
  value: string;
  expiresAt: number | null;
}

const memoryStore = new Map<string, TunnelRecord>();
const memoryKvStore = new Map<string, MemoryKvEntry>();
const readCache = new Map<string, CachedTunnel>();
let tursoSchemaReady = false;

export const CORS_HEADERS: Record<string, string> = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Allow-Methods": "GET, POST, DELETE, OPTIONS",
  "Access-Control-Allow-Headers":
    "Content-Type, Authorization, Accept, Mcp-Session-Id, Last-Event-ID, MCP-Protocol-Version",
  "Access-Control-Expose-Headers":
    "Mcp-Session-Id, Content-Type, MCP-Protocol-Version, WWW-Authenticate",
};

export function jsonResponse(
  body: unknown,
  status = 200,
  extraHeaders?: Record<string, string>
): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      ...CORS_HEADERS,
      "Content-Type": "application/json; charset=utf-8",
      ...extraHeaders,
    },
  });
}

export async function kvPutJson(
  env: Env,
  key: string,
  value: unknown,
  ttlSeconds?: number
): Promise<void> {
  const serialized = JSON.stringify(value);
  if (env.TUNNELS) {
    await env.TUNNELS.put(
      key,
      serialized,
      ttlSeconds ? { expirationTtl: Math.max(60, Math.trunc(ttlSeconds)) } : undefined
    );
    return;
  }
  memoryKvStore.set(key, {
    value: serialized,
    expiresAt: ttlSeconds ? Date.now() + ttlSeconds * 1000 : null,
  });
}

export async function kvGetJson<T>(env: Env, key: string): Promise<T | null> {
  if (env.TUNNELS) {
    const raw = await env.TUNNELS.get(key);
    if (!raw) return null;
    try {
      return JSON.parse(raw) as T;
    } catch {
      return null;
    }
  }
  const entry = memoryKvStore.get(key);
  if (!entry) return null;
  if (entry.expiresAt !== null && Date.now() > entry.expiresAt) {
    memoryKvStore.delete(key);
    return null;
  }
  try {
    return JSON.parse(entry.value) as T;
  } catch {
    return null;
  }
}

export async function kvDelete(env: Env, key: string): Promise<void> {
  if (env.TUNNELS) {
    await env.TUNNELS.delete(key);
    return;
  }
  memoryKvStore.delete(key);
}

function isRecordExpired(record: TunnelRecord, now = Date.now()): boolean {
  return now - record.updatedAt > TTL_SECONDS * 1000;
}

function getCachedTunnel(key: string): TunnelRecord | null {
  const entry = readCache.get(key);
  if (!entry) return null;
  const now = Date.now();
  if (now - entry.cachedAt > WARM_CACHE_TTL_MS || isRecordExpired(entry.record, now)) {
    readCache.delete(key);
    return null;
  }
  return entry.record;
}

function setCachedTunnel(key: string, record: TunnelRecord): void {
  if (readCache.size >= WARM_CACHE_MAX_ENTRIES) {
    const oldestKey = readCache.keys().next().value;
    if (oldestKey !== undefined) {
      readCache.delete(oldestKey);
    }
  }
  readCache.set(key, { record, cachedAt: Date.now() });
}

export function invalidateCachedTunnel(key: string): void {
  readCache.delete(key);
}

function getTursoConfig(env: Env): { url: string; token: string } | null {
  const rawUrl = (env.TURSO_DATABASE_URL || env.TURSO_URL || env.LIBSQL_URL)?.trim();
  const token = (env.TURSO_AUTH_TOKEN || env.TURSO_TOKEN || env.LIBSQL_AUTH_TOKEN)?.trim();
  if (!rawUrl || !token) return null;
  const normalizedUrl = rawUrl
    .replace(/^(libsql|turso):\/\//i, "https://")
    .replace(/\/+$/, "");
  return { url: `${normalizedUrl}/v2/pipeline`, token };
}

function getUpstashConfig(env: Env): { url: string; token: string } | null {
  const url = (env.UPSTASH_REDIS_REST_URL || env.KV_REST_API_URL)?.trim();
  const token = (env.UPSTASH_REDIS_REST_TOKEN || env.KV_REST_API_TOKEN)?.trim();
  if (!url || !token) return null;
  return { url: url.replace(/\/+$/, ""), token };
}

export function isUsingKv(env: Env): boolean {
  return Boolean(env.TUNNELS);
}

export function isUsingTurso(env: Env): boolean {
  return !isUsingKv(env) && getTursoConfig(env) !== null;
}

export function isUsingUpstash(env: Env): boolean {
  return !isUsingKv(env) && !isUsingTurso(env) && getUpstashConfig(env) !== null;
}

export function getStorageBackend(env: Env): StorageBackend {
  if (env.TUNNELS) return "kv";
  if (getTursoConfig(env) !== null) return "turso";
  if (getUpstashConfig(env) !== null) return "upstash";
  return "memory";
}

type TursoArg =
  | { type: "text"; value: string }
  | { type: "integer"; value: string }
  | { type: "null" };

interface TursoCell {
  type: string;
  value?: string | null;
}

interface TursoExecuteResult {
  rows?: TursoCell[][];
  affected_row_count?: number;
}

interface TursoPipelineStepResult {
  type: "ok" | "error";
  response?: {
    type: string;
    result?: TursoExecuteResult;
  };
  error?: {
    message?: string;
    code?: string;
  };
}

interface TursoPipelineResponse {
  results?: TursoPipelineStepResult[];
}

const CREATE_TUNNELS_TABLE_SQL = `
CREATE TABLE IF NOT EXISTS tunnels (
  key TEXT PRIMARY KEY,
  tunnel_url TEXT NOT NULL,
  token TEXT,
  updated_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
)`;

async function tursoExecute(
  env: Env,
  sql: string,
  args: TursoArg[] = [],
  ensureSchema = true
): Promise<TursoExecuteResult> {
  const cfg = getTursoConfig(env);
  if (!cfg) {
    throw new Error("Turso environment variables are not configured");
  }

  const includeSchema = ensureSchema && !tursoSchemaReady;
  const requests: Array<Record<string, unknown>> = [];
  if (includeSchema) {
    requests.push({
      type: "execute",
      stmt: { sql: CREATE_TUNNELS_TABLE_SQL },
    });
  }
  requests.push({
    type: "execute",
    stmt: args.length > 0 ? { sql, args } : { sql },
  });
  requests.push({ type: "close" });

  const response = await fetch(cfg.url, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${cfg.token}`,
      "Content-Type": "application/json",
    },
    body: JSON.stringify({ requests }),
  });

  if (!response.ok) {
    const text = await response.text().catch(() => "");
    throw new Error(`Turso HTTP error (${response.status}): ${text.slice(0, 200)}`);
  }

  const data = (await response.json()) as TursoPipelineResponse;
  const results = data.results ?? [];

  for (const step of results) {
    if (step.type === "error") {
      throw new Error(
        `Turso query failed: ${step.error?.message || step.error?.code || "unknown error"}`
      );
    }
  }

  if (includeSchema) {
    tursoSchemaReady = true;
  }

  const targetStep = results[includeSchema ? 1 : 0];
  return targetStep?.response?.result ?? {};
}

async function upstashCommand<T = unknown>(
  env: Env,
  command: (string | number)[]
): Promise<T> {
  const cfg = getUpstashConfig(env);
  if (!cfg) {
    throw new Error("Upstash Redis environment variables are not configured");
  }

  const response = await fetch(cfg.url, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${cfg.token}`,
      "Content-Type": "application/json",
    },
    body: JSON.stringify(command),
  });

  if (!response.ok) {
    const text = await response.text().catch(() => "");
    throw new Error(`Upstash REST error (${response.status}): ${text.slice(0, 200)}`);
  }

  const data = (await response.json()) as { result?: T; error?: string };
  if (data.error) {
    throw new Error(`Upstash command failed: ${data.error}`);
  }
  return data.result as T;
}

export async function checkStorageHealth(env: Env): Promise<{
  backend: StorageBackend;
  ok: boolean;
  error?: string;
}> {
  const backend = getStorageBackend(env);
  try {
    if (backend === "kv" && env.TUNNELS) {
      await env.TUNNELS.get("__health_probe__");
      return { backend, ok: true };
    }
    if (backend === "turso") {
      await tursoExecute(env, "SELECT 1", [], true);
      return { backend, ok: true };
    }
    if (backend === "upstash") {
      await upstashCommand(env, ["PING"]);
      return { backend, ok: true };
    }
    return { backend, ok: true };
  } catch (err) {
    return {
      backend,
      ok: false,
      error: err instanceof Error ? err.message : "Unknown storage error",
    };
  }
}

export function validateKey(
  key: unknown
): { ok: true; key: string } | { ok: false; error: string } {
  if (typeof key !== "string") {
    return { ok: false, error: "key must be a string." };
  }
  const trimmed = key.trim();
  if (!KEY_REGEX.test(trimmed)) {
    return {
      ok: false,
      error: "key must be 32-128 URL-safe characters (letters, digits, '_' or '-').",
    };
  }
  return { ok: true, key: trimmed };
}

function isPrivateOrReservedIpv4(octets: number[]): boolean {
  const [a, b] = octets;
  if (a === 0) return true;
  if (a === 10) return true;
  if (a === 100 && b >= 64 && b <= 127) return true;
  if (a === 127) return true;
  if (a === 169 && b === 254) return true;
  if (a === 172 && b >= 16 && b <= 31) return true;
  if (a === 192 && b === 0 && octets[2] === 0) return true;
  if (a === 192 && b === 0 && octets[2] === 2) return true;
  if (a === 192 && b === 168) return true;
  if (a === 198 && (b === 18 || b === 19)) return true;
  if (a >= 224) return true;
  return false;
}

function isBlockedHost(hostname: string): boolean {
  const normalized = hostname.toLowerCase().replace(/\.$/, "");
  if (!normalized) return true;

  if (
    normalized === "localhost" ||
    normalized.endsWith(".localhost") ||
    normalized.endsWith(".local") ||
    normalized.endsWith(".internal") ||
    normalized.endsWith(".home.arpa")
  ) {
    return true;
  }

  if (normalized.startsWith("[") && normalized.endsWith("]")) {
    const ipv6 = normalized.slice(1, -1);
    if (
      ipv6 === "::1" ||
      ipv6 === "::" ||
      ipv6.startsWith("fc") ||
      ipv6.startsWith("fd") ||
      ipv6.startsWith("fe8") ||
      ipv6.startsWith("fe9") ||
      ipv6.startsWith("fea") ||
      ipv6.startsWith("feb") ||
      ipv6.startsWith("ff") ||
      ipv6.startsWith("::ffff:") ||
      ipv6.startsWith("0:0:0:0:0:ffff:")
    ) {
      return true;
    }
    return false;
  }

  const ipv4Match = normalized.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (ipv4Match) {
    const octets = ipv4Match.slice(1).map((part) => Number(part));
    if (octets.some((n) => n < 0 || n > 255)) return true;
    return isPrivateOrReservedIpv4(octets);
  }

  if (/^(0x[0-9a-f]+|\d+)$/i.test(normalized) || !normalized.includes(".")) {
    return true;
  }

  return false;
}

export function validateTunnelUrl(
  rawUrl: unknown
): { ok: true; tunnelUrl: string } | { ok: false; error: string } {
  if (typeof rawUrl !== "string") {
    return { ok: false, error: "tunnelUrl must be a string." };
  }
  const trimmed = rawUrl.trim();
  if (!trimmed || trimmed.length > 2048) {
    return { ok: false, error: "tunnelUrl must be a non-empty HTTPS URL." };
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: "tunnelUrl is not a valid URL." };
  }

  if (parsed.protocol !== "https:") {
    return { ok: false, error: "tunnelUrl must use the https:// protocol." };
  }

  if (parsed.username || parsed.password) {
    return { ok: false, error: "tunnelUrl must not include embedded credentials." };
  }

  if (isBlockedHost(parsed.hostname)) {
    return {
      ok: false,
      error: "tunnelUrl cannot target localhost, private, or internal network addresses.",
    };
  }

  return { ok: true, tunnelUrl: parsed.toString() };
}

export async function saveTunnel(
  env: Env,
  key: string,
  record: TunnelRecord
): Promise<void> {
  const backend = getStorageBackend(env);

  if (backend === "kv" && env.TUNNELS) {
    await env.TUNNELS.put(`${KEY_PREFIX}${key}`, JSON.stringify(record), {
      expirationTtl: TTL_SECONDS,
    });
    setCachedTunnel(key, record);
    return;
  }

  if (backend === "turso") {
    const expiresAt = record.updatedAt + TTL_SECONDS * 1000;
    await tursoExecute(
      env,
      `INSERT INTO tunnels (key, tunnel_url, token, updated_at, expires_at)
       VALUES (?, ?, ?, ?, ?)
       ON CONFLICT(key) DO UPDATE SET
         tunnel_url = excluded.tunnel_url,
         token = excluded.token,
         updated_at = excluded.updated_at,
         expires_at = excluded.expires_at`,
      [
        { type: "text", value: key },
        { type: "text", value: record.tunnelUrl },
        record.token !== undefined
          ? { type: "text", value: record.token }
          : { type: "null" },
        { type: "integer", value: String(Math.trunc(record.updatedAt)) },
        { type: "integer", value: String(Math.trunc(expiresAt)) },
      ]
    );
    setCachedTunnel(key, record);
    return;
  }

  if (backend === "upstash") {
    await upstashCommand(env, [
      "SETEX",
      `${KEY_PREFIX}${key}`,
      TTL_SECONDS,
      JSON.stringify(record),
    ]);
    setCachedTunnel(key, record);
    return;
  }

  memoryStore.set(key, record);
}

export async function getTunnel(
  env: Env,
  key: string,
  opts?: { bypassCache?: boolean }
): Promise<TunnelRecord | null> {
  const backend = getStorageBackend(env);
  const bypassCache = opts?.bypassCache ?? false;

  if (backend === "kv" && env.TUNNELS) {
    if (!bypassCache) {
      const cached = getCachedTunnel(key);
      if (cached) return cached;
    }

    const raw = await env.TUNNELS.get(`${KEY_PREFIX}${key}`);
    if (!raw) return null;
    try {
      const parsed = JSON.parse(raw) as TunnelRecord;
      if (typeof parsed?.tunnelUrl === "string" && !isRecordExpired(parsed)) {
        setCachedTunnel(key, parsed);
        return parsed;
      }
      return null;
    } catch {
      return null;
    }
  }

  if (backend === "turso") {
    if (!bypassCache) {
      const cached = getCachedTunnel(key);
      if (cached) return cached;
    }

    const now = Date.now();
    const result = await tursoExecute(
      env,
      `SELECT tunnel_url, token, updated_at
       FROM tunnels
       WHERE key = ? AND expires_at > ?
       LIMIT 1`,
      [
        { type: "text", value: key },
        { type: "integer", value: String(Math.trunc(now)) },
      ]
    );
    const row = result.rows?.[0];
    if (!row || row.length < 3) return null;

    const tunnelUrl = row[0]?.type === "text" ? row[0].value ?? "" : "";
    if (!tunnelUrl) return null;

    const token =
      row[1]?.type === "text" && typeof row[1].value === "string" && row[1].value.length > 0
        ? row[1].value
        : undefined;
    const updatedAt = Number(row[2]?.value ?? now);
    const record: TunnelRecord = {
      tunnelUrl,
      token,
      updatedAt: Number.isFinite(updatedAt) ? updatedAt : now,
    };

    if (isRecordExpired(record, now)) return null;

    setCachedTunnel(key, record);
    return record;
  }

  if (backend === "upstash") {
    if (!bypassCache) {
      const cached = getCachedTunnel(key);
      if (cached) return cached;
    }

    const raw = await upstashCommand<string | null>(env, ["GET", `${KEY_PREFIX}${key}`]);
    if (!raw) return null;
    try {
      const parsed = JSON.parse(raw) as TunnelRecord;
      if (typeof parsed?.tunnelUrl === "string") {
        setCachedTunnel(key, parsed);
        return parsed;
      }
      return null;
    } catch {
      return null;
    }
  }

  const record = memoryStore.get(key);
  if (!record) return null;
  if (isRecordExpired(record)) {
    memoryStore.delete(key);
    return null;
  }
  return record;
}

export async function deleteTunnel(env: Env, key: string): Promise<boolean> {
  readCache.delete(key);
  const backend = getStorageBackend(env);

  if (backend === "kv" && env.TUNNELS) {
    await env.TUNNELS.delete(`${KEY_PREFIX}${key}`);
    return true;
  }

  if (backend === "turso") {
    const result = await tursoExecute(env, "DELETE FROM tunnels WHERE key = ?", [
      { type: "text", value: key },
    ]);
    return Number(result.affected_row_count ?? 0) > 0;
  }

  if (backend === "upstash") {
    const deleted = await upstashCommand<number>(env, ["DEL", `${KEY_PREFIX}${key}`]);
    return Number(deleted) > 0;
  }

  return memoryStore.delete(key);
}
