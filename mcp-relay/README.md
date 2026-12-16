# Ro-Studio + ForgeGUI MCP Relay (Cloudflare Workers)

Unified **Cloudflare Workers** MCP relay for **Ro-Studio Android** + **ForgeGUI MCP** with **per-user MCP OAuth 2.1 login** so every user links their own ForgeGUI account and uses their own credits through a single Claude MCP URL.

## How It Works
- **Single MCP URL for Claude:** `https://<your-worker>.workers.dev/api/mcp/<your-connect-code>`
- **Per-User ForgeGUI Account Linking (MCP OAuth 2.1):** When a user taps **Connect** in Claude, the Worker triggers a native login popup (`/oauth/authorize`) where the user pastes their own ForgeGUI MCP API key (verified live against ForgeGUI and stored per-session in Cloudflare KV), or chooses **Continue with Ro-Studio only**.
- **Unified Tool Merge:** Automatically merges that user's ForgeGUI tools (prefixed `forge_`) into `tools/list` and routes `forge_*` `tools/call` requests directly to ForgeGUI—even when Ro-Studio Android is offline.
- **Persistent Storage:** Uses **Cloudflare KV** (`TUNNELS` binding) for both Ro-Studio tunnels and OAuth sessions.

## OAuth Endpoints
- `GET /.well-known/oauth-protected-resource` (and `/.well-known/oauth-protected-resource/*`)
- `GET /.well-known/oauth-authorization-server`
- `POST /oauth/register` (Dynamic Client Registration)
- `GET / POST /oauth/authorize` (Link ForgeGUI Account UI + live key check)
- `POST /oauth/token` (PKCE S256 `authorization_code` + `refresh_token`)

## Environment Variables (Optional)
- `FORGE_MCP_URL` — defaults to ForgeGUI's production endpoint (`https://azyjlkhpdgafuobyxoax.supabase.co/functions/v1/forgegui-mcp`).
- `FORGE_MCP_TOKEN` — optional fallback key; leave unset when using per-user OAuth linking so each user uses their own ForgeGUI account.
