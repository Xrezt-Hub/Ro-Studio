# Roblox Studio PC (December 2026) vs Ro-Studio Feature Matrix

**Cutoff Date:** December 13, 2026 (Roblox Studio v750)  
**Scope:** Features, APIs, and Studio workflows released, in Beta/Early Access, or officially announced for Roblox Studio PC through December 2026, audited against Ro-Studio's current codebase (`crates/` and `src/`).  
**Note:** This file is an inventory and prioritization roadmap only; none of the missing features below were implemented during the stabilization audit.

## Summary Legend
- **Release status:** `Full Release`, `Beta`, `Early Access`, `Announced Only` (as of Dec 13, 2026).
- **Do we have it:** `yes` (implemented and wired), `partial` (stubs, partial runtime, or subset implemented), `no` (not yet implemented).
- **Difficulty:** `Low`, `Medium`, `High`, `Very High`.
- **Mobile feasibility (Android / Mali-G52 4–6 GB RAM):** `High`, `Medium`, `Low`, `N/A (Cloud/Desktop)`.
- **Priority:** `P0` (critical parity), `P1` (high creator value), `P2` (nice-to-have), `P3` (defer / low ROI on mobile).

---

## 1. Engine, Luau & Scripting

| feature | release status | source | do we have it (yes/partial/no) | difficulty | mobile feasibility | priority |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| Luau New Type Solver (native inference & strictness) | Full Release (Nov 2025) | https://create.roblox.com/roadmap | partial | High | High | P1 |
| Require-by-String & Custom Path Aliases (`@alias`) | Full Release (Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | no | Medium | High | P1 |
| Input Action System (`InputContext`, `InputAction`, `InputBinding`) | Beta (Client Beta) | https://create.roblox.com/roadmap | partial | Medium | High | P1 |
| Motion Sensor Input (gyroscope / accelerometer APIs) | Early Access (Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | no | Low | High | P1 |
| `AssetService:CreateDataModelContent` | Full Release (Mar 2026) | https://create.roblox.com/roadmap | no | Medium | High | P2 |
| Spatial Query Filters (tag/attribute/collision filtering) | Full Release (Apr 2026) | https://create.roblox.com/roadmap | partial | Low | High | P1 |
| `HapticEffect` (haptic vibration & waveform playback) | Beta | https://create.roblox.com/roadmap | partial | Low | High | P2 |
| `EditableMesh` & `EditableImage` APIs | Full Release | https://create.roblox.com/roadmap | yes | High | Medium | P1 |
| Android Native Code Generation (Luau ARM64 JIT/AOT) | Announced Only | https://devforum.roblox.com/t/rdc26-what-we-announced/4865880 | no | Very High | High | P2 |
| Compute Functions (GPU compute shaders from Luau) | Announced Only | https://devforum.roblox.com/t/rdc26-what-we-announced/4865880 | no | Very High | Low | P3 |
| In-Game Creation Persistence APIs | Announced Only | https://devforum.roblox.com/t/rdc26-what-we-announced/4865880 | no | High | Medium | P3 |

## 2. Physics & Character Simulation

| feature | release status | source | do we have it (yes/partial/no) | difficulty | mobile feasibility | priority |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| Avatar Joint Upgrade (`AnimationConstraint` + `BallSocketConstraint` R15) | Full Release (Jan 2026) | https://create.roblox.com/roadmap | yes | High | High | P0 |
| Character Controller Library (`ControllerManager`, `GroundController`, `AirController`) | Full Release (Apr 2026) | https://create.roblox.com/roadmap | partial | High | High | P1 |
| Character Controller Object Interactions | Beta (Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | no | Medium | High | P2 |
| Next Gen Physics Solver | Beta (Dec 2026) | https://devforum.roblox.com/t/release-notes-for-749/5011481 | partial | Very High | Medium | P2 |
| CSG on Meshes + `FragmentAsync` / `SweepAsync` | Full Release (runtime) / Beta (persist) | https://create.roblox.com/roadmap | partial | High | Medium | P2 |
| CSG Delta Replication | Full Release (Oct 2026) | https://create.roblox.com/roadmap | no | Medium | High | P2 |
| Improved Physics Sleep System | Full Release (Mar 2026) | https://create.roblox.com/roadmap | partial | Medium | High | P1 |
| Cone / Capsule / Disc / Rounded Primitives & Collision Summaries | Announced Only | https://devforum.roblox.com/t/rdc26-what-we-announced/4865880 | no | Medium | High | P2 |

## 3. Rendering, Lighting & Materials

| feature | release status | source | do we have it (yes/partial/no) | difficulty | mobile feasibility | priority |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| Unified Lighting (`LightingStyle` / `PrioritizeLightingQuality`) | Full Release (Jul 2025) | https://create.roblox.com/roadmap | partial | High | Medium | P1 |
| Narrow-Cone `SpotLight` & `SurfaceLight` Precision (v750) | Full Release (Dec 2026) | https://create.roblox.com/docs/updates/2026-12-07 | yes | Low | High | P0 |
| Emissive Masks (`SurfaceAppearance.EmissiveMaskContent`) | Full Release (Feb 2026) | https://create.roblox.com/roadmap | partial | Medium | High | P1 |
| SLIM (Scalable Lightweight Interactive Models) + Debug Tints | Beta / Full Release (Debug Tints Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | no | Very High | High | P2 |
| `ParticleEmitter` Detail, Warp & Alpha Erosion | Beta (Dec 2026) | https://devforum.roblox.com/t/release-notes-for-749/5011481 | no | Medium | Medium | P2 |
| Richer Materials (Coat & Ambient Occlusion maps) | Early Access (Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | no | High | Low | P3 |
| Next-Gen Terrain (SDF, Virtual Texturing, 64K worlds) | Early Access (Dec 2026) | https://devforum.roblox.com/t/creator-roadmap-2026-fall-update/4880208 | no | Very High | Low | P3 |
| Orthographic Camera (`Camera.CameraType` / projection) | Beta (Nov–Dec 2026) | https://create.roblox.com/roadmap | yes | Low | High | P1 |
| Mesh Streaming (distance-based LOD streaming) | Early Access (Aug 2026) | https://create.roblox.com/roadmap | no | High | High | P1 |
| `SurfaceAppearance.TintMask` | Beta | https://create.roblox.com/roadmap | no | Low | High | P2 |
| 4K Textures & 120-stud Local Lights | Full Release | https://create.roblox.com/roadmap | partial | Low | Medium | P2 |
| `HandleAdornment.DoubleSided` (v749/v750) | Full Release (Nov 2026) | https://create.roblox.com/docs/updates/2026-11-16 | partial | Low | High | P2 |

## 4. UI & 2D Graphics

| feature | release status | source | do we have it (yes/partial/no) | difficulty | mobile feasibility | priority |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| UI Styling (`StyleSheet`, `StyleRule`, `StyleDerive`, `StyleLink`) | Full Release (Jan 2026) | https://create.roblox.com/roadmap | partial | Medium | High | P1 |
| `StyleQuery` (responsive viewport/device queries) | Full Release (Sep 2026) | https://create.roblox.com/roadmap | partial | Low | High | P1 |
| `UIShadow` & Individual Corner Radii | Full Release (May/Oct 2026) | https://create.roblox.com/roadmap | partial | Medium | Medium | P1 |
| `ParticleEmitter2D` | Full Release (Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | partial | Medium | Medium | P2 |
| `UIBlur` (backdrop blur in ScreenGui) | Beta (Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | partial | Medium | Low | P2 |
| `AnimatedImage` (sprite/animated 2D UI) | Beta (Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | partial | Low | High | P2 |
| `ViewportDisplaySize` | Full Release | https://create.roblox.com/roadmap | partial | Low | High | P1 |
| Radial / Conic `UIGradient` | Announced Only | https://devforum.roblox.com/t/rdc26-what-we-announced/4865880 | no | Low | High | P2 |

## 5. Audio

| feature | release status | source | do we have it (yes/partial/no) | difficulty | mobile feasibility | priority |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| Acoustic Simulation (reverb / occlusion / diffraction) | Full Release (Jan 2026) | https://create.roblox.com/roadmap | partial | High | Medium | P2 |
| Text-to-Speech API (`AudioTextToSpeech`, 11 languages) | Full Release | https://create.roblox.com/roadmap | partial | Medium | High | P2 |
| Speech-to-Text API (`AudioSpeechToText`) | Beta | https://create.roblox.com/roadmap | partial | Medium | High | P2 |
| Studio Audio Debugging Panel (live audio graph & meters) | Full Release (Nov 2026) | https://create.roblox.com/docs/updates/2026-11-30 | no | Medium | High | P2 |
| `VideoFrame` Audio Routing (Audio API integration) | Full Release | https://create.roblox.com/roadmap | no | Medium | Medium | P3 |

## 6. Avatar & Animation

| feature | release status | source | do we have it (yes/partial/no) | difficulty | mobile feasibility | priority |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `AnimationTrack:Stop(0)` Identity Joint Reset (v750) | Full Release (Dec 2026) | https://create.roblox.com/docs/updates/2026-12-07 | yes | Low | High | P0 |
| Animation Graphs, State Machines & Expressions | Full Release (Nov 2026) | https://create.roblox.com/roadmap | partial | High | High | P1 |
| High-Fidelity Motion Matching & Root Motion | Beta (Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | no | Very High | Medium | P3 |
| Avatar Makeup (`MakeupDescription` / layered textures) | Full Release (May 2026) | https://create.roblox.com/roadmap | no | Medium | High | P3 |
| Animation Clip Editor glTF Import/Export | Full Release (Mar 2026) | https://create.roblox.com/roadmap | partial | Medium | High | P2 |
| Avatar Spawn Effects | Full Release (Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | no | Low | High | P2 |
| Unified Avatar Settings Dialog | Full Release | https://create.roblox.com/roadmap | partial | Low | High | P2 |

## 7. Studio Workflow, UI & AI Tooling

| feature | release status | source | do we have it (yes/partial/no) | difficulty | mobile feasibility | priority |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| Next Gen Explorer & Next Gen Studio UI | Full Release (Jan 2026) | https://create.roblox.com/roadmap | partial | High | High | P1 |
| Built-in MCP Server & External LLM Integration | Full Release (Feb 2026) | https://create.roblox.com/roadmap | yes | High | High | P1 |
| AI Playtest Agent | Beta (May 2026) | https://create.roblox.com/roadmap | no | High | Medium | P2 |
| Cube 3D Mesh Generation | Beta | https://create.roblox.com/roadmap | no | High | N/A (Cloud/Desktop) | P3 |
| Universal Importer & 3D Import Queue | Full Release (Aug 2026) | https://create.roblox.com/roadmap | partial | Medium | High | P1 |
| Multi-line Command Bar | Full Release (Nov 2026) | https://create.roblox.com/roadmap | partial | Low | High | P1 |
| Revamped Asset Manager & Draft Status Indicators | Beta (Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | partial | Medium | High | P1 |
| New Studio Camera Controls & Freecam Upgrades | Beta / Full Release | https://create.roblox.com/roadmap | partial | Low | High | P2 |
| Performance Simulator & Multi-Touch Device Emulation | Beta | https://create.roblox.com/roadmap | partial | Medium | High | P2 |
| Package Overrides & Place Version History | Beta / Full Release | https://create.roblox.com/roadmap | partial | Medium | High | P2 |
| Multiple Client Views / Branch & Merge / Project Window | Announced Only | https://devforum.roblox.com/t/rdc26-what-we-announced/4865880 | no | High | Low | P3 |

## 8. Networking, Cloud & Monetization

| feature | release status | source | do we have it (yes/partial/no) | difficulty | mobile feasibility | priority |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| Server Authority (server-authoritative physics & input) | Beta (Dec 2025) | https://create.roblox.com/roadmap | partial | Very High | Medium | P2 |
| `game.ServerRegion` Property | Full Release (Nov 2026) | https://create.roblox.com/roadmap | partial | Low | High | P2 |
| Join Friends in Reserved Servers | Beta (Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | no | Medium | N/A (Cloud/Desktop) | P3 |
| Managed Pricing, Pass Free Trials, Creator Rewards, Badge API Upgrades | Full Release (Jun–Dec 2026) | https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988 | no | Medium | N/A (Cloud/Desktop) | P3 |
| Open Cloud Configs & Data Stores Manager | Full Release | https://create.roblox.com/roadmap | partial | Medium | High | P2 |
| Web Play (WebGPU browser client) | Beta (Nov 2026) | https://create.roblox.com/roadmap | no | Very High | N/A (Cloud/Desktop) | P3 |
