# Contributing to Ro-Studio

This guide covers the workspace layout, Android build requirements, engineering rules, and verification checklist for working on **Ro-Studio** (`com.logosforge.studios.rostudio`) — an **Android-only** Roblox Studio engine built in Rust.

Have questions or want to coordinate on a feature? Join our official [Discord server](https://discord.gg/WpWHUzXDsR).

## Android Development Setup

- **Package ID:** `com.logosforge.studios.rostudio` (`crates/rostudio-android/manifest.yaml`)
- **Toolchain:** Install the latest stable Rust toolchain via [rustup](https://rustup.rs/) with `rustfmt`, `clippy`, and the Android NDK (r27+).
- **64-bit Android build (`arm64-v8a`, `x86_64`):**
  ```bash
  rustup target add aarch64-linux-android x86_64-linux-android
  CARGO_PROFILE_RELEASE_LTO=thin x build -p rostudio-android --platform android --arch arm64 --format apk --release
  ```
- **32-bit Android libraries (`armeabi-v7a`, `x86`):** Built via `tools/android/build-32bit.sh` with Android NDK (`ANDROID_NDK_HOME`).
- See [docs/ANDROID.md](docs/ANDROID.md) for full NDK/SDK configuration, DEX compilation, signing secrets, and `adb logcat` debugging.

## Workspace Layout

| Path | Responsibility |
|---|---|
| `src/` | Studio editor UI, Obsidian AMOLED landscape theme & splash chrome, panels, mobile windows, RuANIMATOR, MCP server, Play orchestration |
| `crates/rostudio-core/` | DataModel (`Document`), settings, binary/XML serialization, profiling, mechanical constants |
| `crates/rostudio-render/` | `wgpu` renderer, WGSL shaders, shadow cascades, SSAO, PostFx, mobile quality profiles |
| `crates/rostudio-engine/` | Luau runtime, engine domains, GUI layout/rendering, touch input, environment probes |
| `crates/rostudio-physics/` | Physics solver, collision detection, joints, and vehicle simulation |
| `crates/rostudio-player/` | Shared `Game` view, offscreen device setup, Playtest loop |
| `crates/rostudio-net/` | Team Create matchmaking, QUIC transport, live replication |
| `crates/rostudio-account/` | Roblox authentication, cloud APIs, asset upload & session management |
| `crates/rostudio-android/` | Android `NativeActivity`, JNI bridges (IME, pointer capture, SAF, accessibility), Java shell, `manifest.yaml` |
| `plugins/` | 17 clean-room built-in Luau Studio plugins |

## Android Engineering Rules

1. **Native Android graphics drivers only:** Do **not** bundle or load third-party driver shims (`Turnip`, `PanVK`, `libadrenotools`). Target standard Android Vulkan 1.1+ and OpenGL ES 3.0+.
2. **Never silently downgrade user quality settings:** Optimize the renderer directly (tile-memory efficiency, shader specialization, pass reduction, shadow culling) and leave quality controls with the user.
3. **Verify WGSL shaders on pipeline builds:** After any change to `shader.wgsl`, `postfx.wgsl`, or `sun_shadow.rs`, run `renderer_pipelines_build_on_this_gpu` before shipping an APK.
4. **Preserve touch & multi-touch isolation:** Floating windows, dialogs, and virtual joysticks must claim their pointer/touch IDs cleanly so UI drags never leak into 3D camera orbit or pinch-to-zoom.
5. **Keep 32-bit compatibility intact:** Never assume `usize == u64` or 64-bit pointer layouts; gate 64-bit-only features with `cfg(target_arch)` or runtime fallbacks.
6. **Maintain JNI & rooted-Android safety:** Every JNI entry point must guard against Rust panics (`catch_unwind`), export cleanly in `librostudio_android.so` (verified by CI `llvm-nm`), keep `GNU_STACK` non-executable, and avoid dynamic `libc++_shared.so` dependencies.

## Code Style & Testing Checklist

- Keep changes focused and minimal; avoid unrelated refactors.
- Run `cargo fmt --check` and avoid introducing new compiler or `clippy` warnings.
- Gate Android-specific JNI/NDK calls behind `#[cfg(target_os = "android")]` so Linux CI host unit tests keep compiling and running cleanly.
- Run the relevant unit tests before pushing:
  ```bash
  cargo check --workspace
  cargo test -p rostudio-core --lib
  cargo test -p rostudio-net --lib
  cargo test -p rostudio-android --lib
  cargo test --lib obsidian_chrome
  cargo test -p rostudio-render --lib -- render::gpu_tests::renderer_pipelines_build_on_this_gpu
  ```

## Branch & Pull Request Workflow

1. Create a descriptive feature or fix branch from `main` (e.g., `feat/obsidian-dock-polish`, `fix/playtest-vehicle-steer`).
2. Write small, atomic commits explaining **why** the change was made.
3. Open a pull request summarizing the change, tested Android devices/ABIs, and any visual or FPS impact.
4. Verify all CI checks pass before merging into `main`.
