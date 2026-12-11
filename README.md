<div align="center">

<img src="assets/icons/rostudio-512.png" alt="Ro-Studio Logo" width="128" height="128" />

# Ro-Studio

**A native, high-performance Roblox Studio engine built in Rust for Android & Desktop.**

[![Version](https://img.shields.io/badge/version-0.0.1-111218?style=for-the-badge&logoColor=white)](https://github.com/ro-stud/Ro-Studio)
[![Platform](https://img.shields.io/badge/platform-Android%2010--15%20%7C%20Desktop-161820?style=for-the-badge&logo=android&logoColor=white)](https://github.com/ro-stud/Ro-Studio)
[![Engine](https://img.shields.io/badge/built%20with-Rust%20%2B%20wgpu%20%2B%20Luau-161820?style=for-the-badge&logo=rust&logoColor=white)](https://github.com/ro-stud/Ro-Studio)
[![License](https://img.shields.io/badge/license-Source--Available-F4F5F8?style=for-the-badge&labelColor=111218)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-Join%20Community-5865F2?style=for-the-badge&logo=discord&logoColor=white)](https://discord.gg/WpWHUzXDsR)

*Build, script, playtest, and publish Roblox experiences natively on your phone, tablet, or computer — no cloud streaming, no emulator lag.*

</div>

---

## Overview

**Ro-Studio** is a native 3D creation environment and Luau runtime written from the ground up in Rust. Instead of streaming a remote desktop or wrapping a slow web view, Ro-Studio renders directly on your device's GPU via **Vulkan** and **OpenGL ES 3** (`wgpu`), runs real **Luau** scripts with **Rapier3D** physics, and delivers a sleek **Obsidian AMOLED** landscape workspace crafted for both touchscreens and hardware mouse/keyboard setups.

> [!IMPORTANT]
> **Official Downloads Only:** Always download Ro-Studio directly from the official GitHub repository (`https://github.com/ro-stud/Ro-Studio`). Never download APKs from third-party mirrors, Telegram channels, or ad-gated redirect links (Linkvertise, LootLabs, AdFly, etc.).

---

## Features

| Category | What You Get |
| :--- | :--- |
| **Native 3D Viewport** | Hardware-accelerated Vulkan & OpenGL ES 3 rendering (`wgpu`), PBR materials, dynamic lighting, skyboxes, terrain voxels, and smooth 60 FPS frame pacing tuned for mobile GPUs (including ARM Mali & Adreno). |
| **Full Studio Workspace** | Unified Obsidian AMOLED interface with Explorer, Properties, Toolbox, Output, Asset Manager, Animation Editor, Terrain Tools, and customizable docked panels. |
| **Real Luau Runtime & Physics** | Embedded Luau VM with live Play / Run testing, client-server simulation, **Rapier3D** rigid-body & joint physics, humanoid characters, and built-in Studio plugins. |
| **Built-In Script Editor** | Monospace syntax-highlighted Luau editor with full-screen portrait/landscape coding mode, quick-symbol bar, find/replace, and live Output diagnostics. |
| **Desktop-Grade Android Input** | Full touch controls, on-screen virtual mouse/joystick, plus native Android **Pointer Capture** for raw hardware mouse deltas, scroll wheel, and full physical keyboard shortcuts. |
| **Cloud & Offline Ready** | Sign in with your Roblox account via quick browser code or session cookie to open cloud experiences, Team Create places, and Toolbox assets — or work 100% offline with local `.rbxl` / `.rbxlx` files and Rojo `.project.json` folders. |

---

## System Requirements

### Android
- **OS:** Android 10 (API 29) or higher (Android 10–15 supported, targeting API 35)
- **GPU:** Vulkan 1.1+ or OpenGL ES 3.0+ (automatic safe fallback to GLES 3 on unstable Vulkan drivers)
- **RAM:** 4 GB minimum recommended (6 GB+ for large places)
- **Supported ABIs:**
  - `arm64-v8a` — Modern 64-bit Android phones & tablets *(recommended for most devices)*
  - `armeabi-v7a` — Older 32-bit ARM devices
  - `x86_64` — 64-bit Chromebooks & Android emulators
  - `x86` — 32-bit emulators
  - `universal` — Single APK containing all 4 ABIs

### Desktop
- **OS:** Linux (Wayland / X11), macOS, or Windows
- **GPU:** Any Vulkan, Metal, DX12, or OpenGL 3.3+ compatible GPU

---

## Installation

1. Visit the official **Releases** page on [`github.com/ro-stud/Ro-Studio`](https://github.com/ro-stud/Ro-Studio/releases).
2. Download the APK matching your device architecture (choose `arm64-v8a` for almost all modern Android phones, or `universal` if unsure).
3. Install the APK on your Android device (enable *Install unknown apps* if prompted).
4. On first launch, Ro-Studio automatically downloads and caches its built-in Studio assets so you can edit offline afterward.

---

## Building from Source

Ro-Studio is built with Cargo and the Android NDK (r27+).

### Desktop
```bash
git clone https://github.com/ro-stud/Ro-Studio.git
cd Ro-Studio
cargo build --release
```

### Android (`arm64-v8a`)
Make sure `ANDROID_HOME` and `ANDROID_NDK_HOME` are configured and `cargo-ndk` + `aarch64-linux-android` target are installed:
```bash
rustup target add aarch64-linux-android
cargo ndk -t arm64-v8a -p 26 -o android/jniLibs build --release -p rostudio-android
```
See [`docs/ANDROID.md`](docs/ANDROID.md) for the complete DEX compilation, resource packaging, and APK signing pipeline.

---

## Community & Contributing

- **Discord:** Join our official community server at [`discord.gg/WpWHUzXDsR`](https://discord.gg/WpWHUzXDsR) for dev updates, test builds, and support.
- **GitHub:** Bug reports, performance profiles, and Pull Requests are welcome at [`github.com/ro-stud/Ro-Studio`](https://github.com/ro-stud/Ro-Studio). Please read [`CONTRIBUTING.md`](CONTRIBUTING.md) before submitting a PR.

---

## License & Legal

Ro-Studio is licensed under the **[Ro-Studio Source-Available License (v1.0)](LICENSE)**.

- **Allowed:** Studying the source code, building for personal non-commercial use, and submitting Pull Requests.
- **Not Allowed:** Re-hosting or mirroring APKs, publishing renamed/rebranded forks, commercial redistribution, or placing Ro-Studio links behind ad-gated shorteners / paywalls (direct links to `https://github.com/ro-stud/Ro-Studio` are required).

Third-party open-source libraries, fonts (`Plus Jakarta Sans`, `Great Vibes`), and icons (`Tabler Icons`) retain their respective permissive licenses as listed in [`CREDITS.md`](CREDITS.md).

*Ro-Studio is an independent project by LogosForge Studios and is not affiliated with, endorsed by, or sponsored by Roblox Corporation. "Roblox" and "Roblox Studio" are registered trademarks of Roblox Corporation.*
