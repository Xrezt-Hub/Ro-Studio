//! The GPU renderer: the wgpu viewport renderer with its scene build,
//! lighting, shadow maps, skinning and effects. No mlua, rapier3d or parry3d
//! dependencies. The scene probe
//! that casts rays through the collision meshes is engine's (`env_probe`);
//! its GPU half is [`render::env_probe_gpu`] and stays here.
//!
//! What is not added here: anything that runs Luau or steps physics, editor
//! state, and any reference to `rustudio-engine` or the studio crate — those
//! do not compile. `cargo test -p rustudio-render` and
//! `cargo build -p rustudio-render --example dof_regression` build without
//! the editor.

pub mod quality;
pub mod postfx;
pub mod occlusion;
pub mod render;
pub mod gpu_timing;
pub mod gpu_health;
pub mod gpu_caps;
pub mod pipeline_cache;
pub mod world_gui;
pub mod sun_shadow;
pub mod highlight;
pub mod adorn;
pub mod water;
pub mod clouds;
pub mod skin;
pub mod skin_gpu;
pub mod wrap;
pub mod hsr;
pub mod lightgrid;
pub mod lightocc;
pub mod matpack;
pub mod grass_temporal;
pub mod effects;
pub mod lighting;
pub mod scene;
pub mod camera;
pub mod snapshot;

/// Stack size (8 MiB) reserved for WGSL parsing and pipeline compilation on
/// mobile platforms where default worker/UI thread stacks are small.
pub const SHADER_STACK_SIZE: usize = 8 * 1024 * 1024;

#[cfg(any(target_os = "ios", target_os = "android"))]
std::thread_local! {
    static ON_SHADER_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Executes `work` on a dedicated 8 MiB stack thread on mobile targets so
/// deep WGSL/naga recursion cannot overflow small platform stacks. If the
/// caller is already running on a shader-stack thread, executes inline to
/// prevent nested thread spawning.
#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) fn with_shader_stack<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    if ON_SHADER_THREAD.with(|flag| flag.get()) {
        return work();
    }
    let slot = std::sync::Mutex::new(Some(work));
    std::thread::scope(|scope| {
        let spawned = std::thread::Builder::new()
            .name("wgsl-shader-compile".to_owned())
            .stack_size(SHADER_STACK_SIZE)
            .spawn_scoped(scope, || {
                ON_SHADER_THREAD.with(|flag| flag.set(true));
                let task = slot
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .take()
                    .expect("shader compile closure missing");
                task()
            });
        match spawned {
            Ok(handle) => match handle.join() {
                Ok(result) => result,
                Err(payload) => std::panic::resume_unwind(payload),
            },
            Err(_) => {
                // Fall back to inline execution if the OS refuses to spawn a thread.
                let task = slot
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .take()
                    .expect("shader compile closure missing");
                task()
            }
        }
    })
}

/// On desktop targets the default thread stack is already large enough; run inline.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
#[inline]
pub(crate) fn with_shader_stack<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    work()
}
