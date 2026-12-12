# Ro-Studio Bug Ledger (`autonomous/deep-audit-2026-12-13`)

Every suspected issue is classified as `CONFIRMED BUG`, `MATCHES ROBLOX`, or `UNVERIFIED`, and every fix is tagged honestly as `TESTED`, `VERIFIED BY SOURCE`, or `UNVERIFIED`.

---

## Fixed Bugs

### BUG-001 — Character Death Rigid-Drop / Sinking Into Baseplate (Priority 1)
- **Classification:** `CONFIRMED BUG`
- **Status:** `FIXED` (`TESTED`) — Commit `d8069db8aee38acd1f3fdc6bf71825f12c4ee5c0`
- **Evidence:** Video frames from `1000007034.mp4` (`vid_16.png`–`vid_22.png`) showed the R15 character sinking straight down ~1.5–2 studs into Baseplate upright as a single rigid block (`LeftFoot` underground, zero limb detachment or collapse).
- **Root Cause:** Built-in Baseplate sets `StarterPlayer.AvatarJointUpgrade = Enabled (2)` and `StarterPlayer.CharacterBreakJointsOnDeath = false` (matching Roblox Studio 2026). `kill_character()` (`crates/rostudio-player/src/play.rs`) and `npc_kill()` (`crates/rostudio-player/src/play_npc.rs`) only handled `break_joints == true`, leaving all 15 `AnimationConstraint`s `Enabled = true, IsKinematic = true` (rigid welds), keeping leg/foot `CanCollide = false`, and applying zero collapse impulse. `Humanoid.BreakJointsOnDeath` stub default in `crates/rostudio-core/src/api_stubs.rs` was also `"false"` instead of `"true"`.
- **Fix:** Disables all `AnimationConstraint`s (`Enabled = false, IsKinematic = false`, replicated) on ragdoll death so `BallSocketConstraint`s articulate freely; enables `CanCollide = true` on all limbs while setting invisible `HumanoidRootPart.CanCollide = false`; applies collapse/scatter linear + angular velocities (`death_ragdoll_motion()`); guards `hum_outs` if `hum_pre(dt)` kills the character on that frame; fixes `Humanoid.BreakJointsOnDeath` stub default to `"true"`.
- **Verification (`TESTED`):** Added `baseplate_r15_ragdoll_death_collapses_and_respawns` (`up_y = 0.06..0.11`, `LeftFoot.y = 1.51`, clean respawn) and `classic_break_joints_death_scatters_and_repeated_deaths_recover` (`TakeDamage(200)` mid-jump scatter + repeated Escape->Respawn). Both pass in `cargo test -p rostudio-player --lib`.

### BUG-002 — Corrupt/Truncated `.rbxm` Plugins With Valid `<roblox!` Header Not Purged on Open (Priority 2)
- **Classification:** `CONFIRMED BUG`
- **Status:** `FIXED` (`TESTED`) — Commit `81a0dd7e5a50a5aa861ee11a0d7747e63d841fcb`
- **Root Cause:** `Store::open()` (`src/plugin_store/mod.rs:341, 383`) checked `is_valid_model_file()` (256-byte magic header check only) instead of `verify_model_file()` (full `Document::decode`). Truncated `.rbxm` files with a `<roblox!` header survived startup, stayed marked as `present`, and failed repeatedly instead of triggering auto-repair.
- **Fix:** Switched `Store::open()` startup validation to `verify_model_file()`.
- **Verification (`TESTED`):** All 23/23 `plugin_store` tests pass, including `zero_byte_and_corrupt_rbxm_are_not_installed_and_get_cleaned`.

### BUG-003 — `AnimationTrack:Stop(0)` Left Character Joints Frozen Instead of Resetting to Identity (Priority 3)
- **Classification:** `CONFIRMED BUG` (diverged from Roblox Studio v750, Dec 9, 2026)
- **Status:** `FIXED` (`TESTED`) — Commit `799c754889cb168afaad2c41863a1edba46704ba`
- **Root Cause:** `step_filtered()` in `crates/rostudio-engine/src/domains/anim_tracks.rs:1645` dropped cached rig bindings when no active tracks remained without resetting their joint `Transform`s to Identity, explicitly implementing pre-v750 freeze behavior.
- **Fix:** When a rig leaves `t.animated` (no active tracks remain), writes Identity `Xform` to its bound joints while preserving `WeightCurrent` on the stopped track.
- **Verification (`TESTED`):** Added `near(motor.Transform.X, 0)` after `Stop(0)` in `src/selftest/anim.rs`; all 4/4 `selftest::anim` tests pass.

### BUG-004 — `UnionOperation` `PhysicsData` Collision Hulls Shadowed by Reflection Default `PhysicalConfigData` (Priority 3)
- **Classification:** `CONFIRMED BUG`
- **Status:** `FIXED` (`TESTED`) — Commit `bf4f03ec4f049ebaa8a17c9c16254d000ef78d2d`
- **Root Cause:** `physics_blob()` (`crates/rostudio-physics/src/physics_mesh.rs:289`) called `Document::prop(r, "PhysicalConfigData")` before `"PhysicsData"`. On `UnionOperation`s without an explicit `PhysicalConfigData`, `Document::prop` fell back to `rbx_reflection_database`'s placeholder `BLOCK` blob, shadowing real convex hull `PhysicsData` and collapsing CSG collisions to bounding boxes.
- **Fix:** Check explicitly stored `inst.properties` for `["PhysicalConfigData", "PhysicsData"]` before falling back to reflection defaults.
- **Verification (`TESTED`):** All 134/134 non-ignored `rostudio-physics` unit tests pass, including `of_part_id_reads_physics_data_and_binary_string`.

### BUG-005 — Custom Vector Icon Glyph Fallback Panic in `ti::glyph` (Priority 2)
- **Classification:** `CONFIRMED BUG`
- **Status:** `FIXED` (`TESTED`) — Commit `07d48db42ab7458db4ac81fdd4ebe5ca8943221f`
- **Root Cause:** `ti::glyph()` (`crates/rostudio-engine/src/ti.rs:197`) mapped `"rs-assistant"` -> `"ai-agent"` and `"rs-windowed"` -> `"app-window"` in `lookup`, then queried `outline().get(name)` instead of `outline().get(lookup)`, returning `None` and causing `ti::text()` to panic via `.expect("named Tabler icon")`.
- **Fix:** Changed `outline().get(name)` to `outline().get(lookup)`.
- **Verification (`TESTED`):** `ti::tests::custom_drawn_icons_registered_and_have_glyph_fallback` passes.

### BUG-006 — Narrow-Cone `SpotLight` / `SurfaceLight` Falloff Clipped Below ~5° (Priority 5)
- **Classification:** `CONFIRMED BUG` (Roblox Studio v750 Dec 2026 parity)
- **Status:** `FIXED` (`TESTED`) — Commit `e04311c06ab5b0b6c2589a988e2437ee32a6734b`
- **Root Cause:** Both `crates/rostudio-render/src/shader.wgsl:814` and `crates/rostudio-render/src/effects.rs:213` clamped `(1.0 - cos_cut)` to `1e-3`, clipping narrow cones (< ~5.1°) prematurely.
- **Fix:** Lowered floor to `1e-5`, preserving narrow-cone precision while preventing division by zero.
- **Verification (`TESTED`):** `lightgrid::tests::spot_cone_and_surface_rectangle` passes.

---

## Feature Implemented (Priority 4)

### FEAT-001 — Real-State "Plugins are loading" Dialog
- **Status:** `IMPLEMENTED` (`TESTED`) — Commit `c56a96528f77695e64c8cec6766adec1f018e19c`
- **Files:** `src/plugin_store/manager.rs`, `src/plugin_store/ui.rs`, `src/app.rs`
- **Behavior:** Tracks real startup/synced plugin batches in `PluginLoadingState`, never appears when 0 plugins are queued (zero fake delay), auto-closes immediately on clean completion, and surfaces failures or 15s stall / 30s hard timeouts with Dismiss and Manage Plugins actions in the Obsidian theme.
- **Verification (`TESTED`):** `plugin_loading_dialog_tracks_progress_auto_closes_and_handles_errors_and_timeouts` passes.

---

## Open / Pre-Existing Test Failures & Unverified Items (Not Regressions)

| ID | Location | Classification | Notes |
| :--- | :--- | :--- | :--- |
| OPEN-001 | `crates/rostudio-player/src/play_humanoid.rs:2816` (`ragdoll_motor_disable_ballsocket_and_recovery`) | `MATCHES ROBLOX` (stale test) | Assumes legacy `Motor6D` on default R15 spawn, whereas Roblox 2026 defaults `AvatarJointUpgrade` ON. |
| OPEN-002 | `crates/rostudio-net/src/writer.rs:817` (`source_hash_matches_studio_and_inline_record_is_consumed`) | Stale test constant | Rebrand (`50fb5dcb`) changed test string to `"-- rostudio synchronization probe\nreturn 2\n"` without updating the hardcoded Blake2b-128 expected bytes. Wire encoder itself is unaffected. |
| OPEN-003 | `crates/rostudio-engine/src/gui_input.rs:5249` (`surface_specs_follow_the_journal_and_place_like_before`) | `MATCHES ROBLOX` (stale test) | `Instance.new("SurfaceGui")` defaults `SizingMode = FixedSize (0)` -> `[800, 600]` in reflection DB; test expects `[200, 100]` (`PixelsPerStud`). |
| OPEN-004 | `crates/rostudio-render/src/skin.rs:2338` (`mismatched_native_skin_falls_back_to_auto_skin_for_smart_bones`) | `UNVERIFIED` (open pre-existing bug) | Skinned `MeshPart` with mismatched native bone names returns `"OldRigBone"` instead of falling back to `"__AutoSkinAnchor"` for SmartBone auto-skinning. Needs dedicated skinning audit. |
| OPEN-005 | `crates/rostudio-render/src/effects.rs:3104` (`may_draw_detects_workspace_effects_without_consuming_fresh`) | `UNVERIFIED` (open pre-existing test) | Panics on `workspace` lookup in test setup. |
| OPEN-006 | `crates/rostudio-render/src/render.rs:1148` (`glass_transparency_transitions_update_pass_slots_and_raw_consistently`) | Stale test assertion | `shader.wgsl` already excludes Glass via `eff_kind`; test asserts old identifier `kind`. |
| OPEN-007 | `crates/rostudio-render/src/pipeline_cache.rs:229` (`nothing_before_init`) | Stale test assertion | Filename now includes hash suffix (`_15df3549b31e6137.bin`). |
| OPEN-008 | `src/virtual_mouse.rs` (3 tests), `src/icons.rs:137`, `src/plugin_host/tests.rs:456`, `src/mobile_windows.rs:2285`, `src/anim_editor.rs:12515` | Stale tests (pre-existing) | Tabler font not installed in headless test `egui::Context`, 512x512 rebranded logo, `.luau` plugin support added, mobile window count updated, literal string check in `anim_editor.rs`. |
| OPEN-009 | Real Android / Mali-G52 on-device verification | `UNVERIFIED` (host Linux only) | All Rust unit/integration tests ran on x86_64 Linux; on-device Android APK build, Mali-G52 frame pacing, touch input, and live death animation require phone testing. |
