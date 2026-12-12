# Bug Tracker (`autonomous/deep-audit-2026-12-13`)

Classification legend: `CONFIRMED BUG` | `MATCHES ROBLOX` | `UNVERIFIED`  
Verification legend: `TESTED` | `VERIFIED BY SOURCE` | `UNVERIFIED`

| ID | Subsystem | Classification | Symptom | Evidence | Root Cause | Fix | Verification | Status |
|---|---|---|---|---|---|---|---|---|
| BUG-001 | Character Death / Physics | CONFIRMED BUG | On Escape -> Respawn (and death), R15 character plays "oof", health drops to 0, then sinks halfway into Baseplate upright as a single rigid block instead of breaking joints and scattering limbs. | User screen recording `1000007034.mp4` (00:08–00:13) captured on Android build of `3b9a61b`; Output shows `Character body: 16 parts, 15 ...`. | Investigating full pipeline (commits `565c386`/`847fe38` + live death/respawn path). | Pending root-cause proof. | UNVERIFIED | IN PROGRESS |
