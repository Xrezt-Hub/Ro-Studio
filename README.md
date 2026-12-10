<p align="center">
  <img src="assets/icons/rostudio-256.png" width="128" alt="Ro-Studio Icon">
</p>

<h1 align="center">Ro-Studio</h1>

<p align="center">
  <strong>Native Android &amp; Desktop Roblox Studio Engine, written in Rust.</strong><br>
  Open, edit, script, animate, and playtest Roblox places natively with real Luau, physics, characters, touch &amp; mouse controls, and full Cloud / Team Create workflows.
</p>

---

## Overview

**Ro-Studio** (`com.logosforge.studios.rostudio`) is a proprietary, native Rust studio environment engineered for Android phones, tablets, Chromebooks, and desktop platforms. It pairs a high-contrast **Obsidian AMOLED landscape UI** with native Vulkan 1.1+ / OpenGL ES 3.0+ rendering, a full Luau runtime, multi-client Playtest simulation, and built-in Studio tooling.

![Editing a place in Ro-Studio on Android](docs/images/android-editor.jpg)

![Playing a test place in Ro-Studio](docs/images/play.png)

## Key Features

- **Obsidian AMOLED Landscape UI:** High-contrast `#070709` obsidian canvas, rounded `#121319` panels with hairline borders, animated splash/loading screen, and custom OFL-1.1 typography (`Plus Jakarta Sans` paired with `Great Vibes` script wordmarks).
- **4-ABI Native Android Engine:** Full native builds for `arm64-v8a`, `armeabi-v7a`, `x86_64`, and `x86`, with 16 KB page alignment, non-executable `GNU_STACK`, and rooted-Android (Android 10–15) compatibility.
- **Native Vulkan 1.1+ & OpenGL ES 3.0+ Renderer:** User-controlled graphics settings, tile-memory optimized passes, shadow cascades, SSAO, PostFx, glass transparency, and live performance telemetry (see [docs/ANDROID.md](docs/ANDROID.md)).
- **Android NDK Screen-Awareness & Accessibility Bridge:** Exposes live semantic UI nodes from the `egui` studio surface to Android's `AccessibilityNodeProvider`, `ViewStructure`, and `AssistContent` over JNI.
- **Desktop-Grade Input on Mobile:** Touch-friendly floating collapsible panels, virtual joystick, pinch-to-zoom camera with multi-touch isolation, plus full hardware keyboard and Android pointer-capture mouse support.
- **Complete Studio Editor:** Explorer, Properties, Output, Script Editor with Luau IntelliSense, Move/Scale/Rotate gizmos, Terrain tools, Smart Bones, RuANIMATOR keyframe & graph editor, and full Undo/Redo history.
- **Playtest & Server Authority:** Run places locally with separate Server and Client VMs (single player or 1–4 local clients via **Server & Clients**), `Server` / `Automatic` authority modes, R15/R6 characters, vehicles, physics solver, audio, tweens, and 2D/3D GUIs.
- **Built-in Studio Plugins & Toolbox:** 17 clean-room built-in Luau Studio plugins (`plugins/`), Creator Store / Catalog / Inventory Toolbox browser, and local plugin backup & safe-mode recovery.
- **Files, Cloud & Team Create:** Native `.rbxl`, `.rbxlx`, `.rbxm`, `.rbxmx`, and `*.project.json` support, Android SAF / Scoped Storage document provider, Roblox Cloud Save/Publish, and Team Create live collaboration.
- **MCP Studio Bridge:** Built-in Model Context Protocol server and foreground service for AI-assisted scene inspection, scripting, and animation automation.

## Platforms

| Platform | Architecture | Graphics Backend | Status |
|---|---|---|---|
| Android Physical Devices (64-bit) | `arm64-v8a` | Vulkan 1.1+ / OpenGL ES 3.0+ | Supported |
| Android Physical Devices (32-bit) | `armeabi-v7a` | Vulkan 1.1+ / OpenGL ES 3.0+ | Supported |
| Android Emulators & Chromebooks (64-bit) | `x86_64` | Vulkan / OpenGL ES 3.0+ | Supported |
| Android Emulators & Devices (32-bit) | `x86` | Vulkan / OpenGL ES 3.0+ | Supported |
| Desktop (Linux / macOS / Windows) | `x86_64` / `aarch64` | Vulkan / Metal / DX12 | Supported |

## Installing on Android

Signed release APKs (`arm64-v8a`, `armeabi-v7a`, `x86_64`, `x86`, and `universal`) plus `SHA256SUMS-android.txt` are produced automatically by the [Android APK Build](.github/workflows/android-apk.yml) workflow.

- **On Device:** Download `rostudio-v<version>-arm64-v8a-release.apk` (for modern 64-bit Android phones/tablets) and open it to install.
- **Via ADB:**
  ```bash
  adb install -r rostudio-v<version>-arm64-v8a-release.apk
  ```
- **Emulators / 32-bit Devices:** Use the matching `x86_64`, `armeabi-v7a`, `x86`, or `universal` APK.

## Building from Source

### Desktop

```bash
cargo build --release
cargo run
```

### Android APKs (All 4 ABIs)

Requirements: stable Rust toolchain (1.95+), JDK 17, Android SDK (API 35 & Build-Tools 35.0.0), Android NDK (r25+), and `xbuild`.

```bash
# 64-bit targets
rustup target add aarch64-linux-android x86_64-linux-android
cargo install xbuild

# Build 64-bit release APK
CARGO_PROFILE_RELEASE_LTO=thin x build -p rostudio-android --platform android --arch arm64 --format apk --release

# Add 32-bit native libraries (armeabi-v7a, x86)
export ANDROID_NDK_HOME=/path/to/android-ndk
APK=target/x/release/android/rostudio-android.apk tools/android/build-32bit.sh armeabi-v7a x86
```

See [docs/ANDROID.md](docs/ANDROID.md) for complete NDK/SDK setup, signing configuration, and device debugging instructions.

## Signing In

Ro-Studio works offline without an account. To access cloud places, private assets, DataStores, or Team Create, open the Account menu and choose **Sign in with your browser** (quick-login code) or provide a `.ROBLOSECURITY` session token. See [docs/AUTH.md](docs/AUTH.md) for details.

## Documentation

- [docs/ANDROID.md](docs/ANDROID.md) — Android build pipeline, touch/mouse input, and mobile architecture
- [docs/DEVELOPING.md](docs/DEVELOPING.md) — Workspace crate map, CLI harness, and test suites
- [docs/MECHANICS.md](docs/MECHANICS.md) — Engine tuning constants and physical measurements
- [docs/ENGINE-GAPS.md](docs/ENGINE-GAPS.md) — Luau engine API coverage tracker
- [docs/TEAMCREATE.md](docs/TEAMCREATE.md) — Team Create networking and replication protocol
- [docs/AUTH.md](docs/AUTH.md) — Authentication and cloud API flows
- [plugins/README.md](plugins/README.md) — Built-in Studio plugins reference
- [CONTRIBUTING.md](CONTRIBUTING.md) — Engineering standards, mobile rules, and PR checklist
- [CREDITS.md](CREDITS.md) — Runtime CDN assets, bundled fonts/icons, and vendored crate notices

## Roblox Terms of Use & Affiliation

Ro-Studio is an independent project and is not created, endorsed, or supported by Roblox Corporation. "Roblox" and "Roblox Studio" are trademarks of Roblox Corporation.

This project strictly respects Roblox's Terms of Use and is designed solely for legitimate local editing, local playtesting, and authorized Roblox Cloud / Team Create workflows. No Roblox Studio binaries or proprietary Roblox assets are redistributed in this repository; standard runtime content is fetched directly from Roblox's CDN on first launch.

## License

Copyright (c) 2026 LogosForge Studios. All rights reserved.

Ro-Studio is proprietary, closed-source software governed by [LICENSE](LICENSE). [LICENSE-MIT](LICENSE-MIT) is retained solely to satisfy the copyright and permission notice requirements of the original MIT-licensed baseline components; third-party vendored crates in `vendor/` and bundled OFL-1.1 / MIT assets remain under their respective licenses (see [CREDITS.md](CREDITS.md)).
