## Summary

- What problem does this PR solve or what Android feature does it add?

## Verification

- [ ] `cargo check --workspace` passes with 0 errors
- [ ] Relevant unit tests pass (`rostudio-core`, `rostudio-net`, `rostudio-android`, `obsidian_chrome`, etc.)
- [ ] If shaders/rendering changed: `cargo test -p rostudio-render --lib -- render::gpu_tests::renderer_pipelines_build_on_this_gpu` passes
- [ ] `com.logosforge.studios.rostudio` package ID, JNI exports, 32-bit compatibility, and rooted-Android safety preserved

## Tested Android Devices / ABIs

- [ ] `arm64-v8a` (64-bit Android phone / tablet)
- [ ] `armeabi-v7a` (32-bit ARM Android device)
- [ ] `x86_64` / `x86` (Chromebook / Android emulator)
- Device model, Android OS version, & GPU notes:

## Screenshots / Notes

<!-- Attach before/after screenshots or FPS measurements if this changes UI or rendering. Questions? Join our Discord: https://discord.gg/WpWHUzXDsR -->
