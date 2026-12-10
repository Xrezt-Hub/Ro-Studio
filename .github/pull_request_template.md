## Summary

- What problem does this PR solve or what feature does it add?

## Verification

- [ ] `cargo check --workspace` passes with 0 errors
- [ ] Relevant unit tests pass (`rostudio-core`, `rostudio-net`, `rostudio-android`, `obsidian_chrome`, etc.)
- [ ] If shaders/rendering changed: `cargo test -p rostudio-render --lib -- render::gpu_tests::renderer_pipelines_build_on_this_gpu` passes
- [ ] If Android code changed: `com.logosforge.studios.rostudio` package ID, JNI exports, 32-bit compatibility, and rooted-Android safety preserved

## Tested Platforms / Devices

- [ ] Desktop (Linux / macOS / Windows)
- [ ] Android (`arm64-v8a` / `armeabi-v7a` / `x86_64` / `x86`)
- Device / OS notes (if applicable):

## Screenshots / Notes

<!-- Attach before/after screenshots or FPS measurements if this changes UI or rendering. -->
