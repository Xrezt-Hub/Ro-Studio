# Ro-Studio + ForgeGUI MCP Relay (Cloudflare Workers)

Unified **Cloudflare Workers** MCP relay for **Ro-Studio Android** + **ForgeGUI MCP** so Claude only needs a single MCP URL.

## What It Does
- **Single MCP Endpoint for Claude:** `https://<your-worker>.workers.dev/api/mcp/<your-connect-code>` (or `/mcp/<your-connect-code>`).
- **Unified Tools (`Ro-Studio` + `ForgeGUI`):** Automatically merges ForgeGUI's tools (prefixed `forge_`) into `tools/list` and routes `forge_*` `tools/call` requests directly to ForgeGUI—even when Ro-Studio is offline.
- **ChatGPT Custom GPT Bridge:** `/api/gpt/openapi.json`, `/api/gpt/tools`, and `/api/gpt/call` also include ForgeGUI tools.
- **Persistent Tunnel Storage:** Supports **Cloudflare KV** (`TUNNELS` binding, recommended), **Turso SQLite**, **Upstash Redis**, or in-memory fallback.

---

## Deploy to Cloudflare Workers

### Option A: Cloudflare Dashboard (GitHub Auto-Deploy)
1. Open **Cloudflare Dashboard → Workers & Pages → Create → Workers → Connect to Git**.
2. Select `Xrezt-Hub/Ro-Studio`.
3. Set **Root directory** to `mcp-relay` and **Deploy command** to `npx wrangler deploy`.
4. *(Recommended)* Go to **Storage & Databases → KV → Create namespace** (e.g. `rostudio-tunnels`), then in your Worker's **Settings → Bindings → Add → KV Namespace**, bind it with Variable name **`TUNNELS`**.
5. In your Worker's **Settings → Variables and Secrets**, add:
   - `FORGE_MCP_URL` — your ForgeGUI MCP endpoint URL
   - `FORGE_MCP_TOKEN` *(Secret)* — your ForgeGUI MCP API key

### Option B: CLI (`wrangler`)
```bash
cd mcp-relay
npm install
npx wrangler kv namespace create TUNNELS   # paste the returned id into wrangler.toml
npx wrangler secret put FORGE_MCP_URL
npx wrangler secret put FORGE_MCP_TOKEN
npx wrangler deploy
```

---

## Connect Ro-Studio & Claude
1. Verify health: `GET https://<your-worker>.workers.dev/api/health?probe=1` — check `storage: "kv"` and `forgeConfigured: true`.
2. In **Ro-Studio Android → MCP Settings → Relay URL**, paste `https://<your-worker>.workers.dev`.
3. In **Claude**, add the single permanent MCP URL: `https://<your-worker>.workers.dev/api/mcp/<your-connect-code>`.
