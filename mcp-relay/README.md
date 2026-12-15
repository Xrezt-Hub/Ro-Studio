# RoStudio + ForgeGUI MCP Relay (Cloudflare Workers)

Unified **Cloudflare Workers** MCP relay for **RoStudio Android** that merges **ForgeGUI MCP** tools (`forge_*`) into the same MCP URL so Claude only needs **one** MCP connection.

---

## Deploy on Cloudflare Workers (Free Tier)

### Option A: Cloudflare Dashboard (GitHub Auto-Deploy — No CLI Needed)
1. Open **Cloudflare Dashboard → Workers & Pages → Create → Workers → Connect to Git**.
2. Select `Xrezt-Hub/Ro-Studio`.
3. Set **Root directory** to `mcp-relay` and **Deploy command** to `npx wrangler deploy`.
4. Click **Deploy**.

### Option B: CLI (`wrangler`)
```bash
cd mcp-relay
npm install
npx wrangler deploy
```

---

## Configure Storage & ForgeGUI Merge

1. **Storage (recommended — Cloudflare KV, free tier):**
   - Go to **Workers & Pages → KV → Create a namespace** named `TUNNELS`.
   - Open your `rostudio-mcp-relay` Worker → **Settings → Bindings → Add → KV Namespace**:
     - Variable name: `TUNNELS`
     - KV namespace: `TUNNELS`
   - *(Optional fallback: if `TUNNELS` isn't bound, it falls back to `TURSO_DATABASE_URL` + `TURSO_AUTH_TOKEN`, then `UPSTASH_REDIS_REST_URL` + `UPSTASH_REDIS_REST_TOKEN`, then in-memory.)*

2. **Wire ForgeGUI MCP:**
   In your Worker → **Settings → Variables and Secrets**, add:
   - `FORGE_MCP_URL` = your ForgeGUI MCP Streamable HTTP URL
   - `FORGE_MCP_TOKEN` = *(optional)* Bearer token if your ForgeGUI MCP requires auth

3. **Connect RoStudio & Claude:**
   - **RoStudio Android → MCP Settings → Relay URL:** `https://rostudio-mcp-relay.<your-subdomain>.workers.dev`
   - **Claude MCP URL (single unified endpoint):** `https://rostudio-mcp-relay.<your-subdomain>.workers.dev/api/mcp/<your-connect-code>`
   - **Health check:** `GET /api/health?probe=1` (confirms `storage: "kv"` and `forgeEnabled: true`)
