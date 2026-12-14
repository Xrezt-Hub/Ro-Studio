//! `--headless` / `--no-render`: run the app with no window, no compositor
//! and no display server (no gamescope or Xvfb wrapper).
//!
//! `--headless` makes a wgpu device without a surface and paints each egui
//! frame into an offscreen Rgba8Unorm texture the size of `--window WxH`;
//! `ViewportCommand::Screenshot` reads that texture back and answers with an
//! `Event::Screenshot` the next frame, as eframe does for a window, so the
//! harness (--shots, --screenshot) is the same code. `--no-render` makes no
//! device at all: simulation, scripts, physics and audio state run, egui
//! lays the frame out, nothing is drawn, and screenshots come back empty
//! (the harness writes no picture, only the log and frame times).
//!
//! Frames are paced at 60 Hz (a display's vsync, which a windowed test run
//! gets from gamescope) except under --bench, which measures unpaced.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_wgpu::wgpu;

pub struct Options {
    pub size: [u32; 2],
    pub render: bool,
    pub paced: bool,
}

/// The wgpu device as eframe would make it (rostudio's limits and
/// features: main.rs), without a surface.
fn render_state(config: &egui_wgpu::WgpuConfiguration) -> Result<egui_wgpu::RenderState, String> {
    pollster::block_on(async {
        let instance = config.wgpu_setup.new_instance().await;
        egui_wgpu::RenderState::create(config, &instance, None, egui_wgpu::RendererOptions::default())
            .await
            .map_err(|e| e.to_string())
    })
}

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

fn target(rs: &egui_wgpu::RenderState, size: [u32; 2]) -> Target {
    let texture = rs.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen frame"),
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: rs.target_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    Target { texture, view }
}

/// The frame's pixels (the same conversion as egui_wgpu's window capture).
fn read_back(rs: &egui_wgpu::RenderState, t: &Target, size: [u32; 2]) -> egui::ColorImage {
    let [w, h] = size;
    let row = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = rs.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("offscreen readback"),
        size: (row * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = rs.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        t.texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    rs.queue.submit([enc.finish()]);
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = rs.device.poll(wgpu::PollType::wait_indefinitely());
    if !matches!(rx.recv(), Ok(Ok(()))) {
        return egui::ColorImage::new([0, 0], Vec::new());
    }
    let order = match rs.target_format {
        wgpu::TextureFormat::Bgra8Unorm => [2, 1, 0, 3],
        _ => [0, 1, 2, 3],
    };
    let Ok(data) = slice.get_mapped_range() else {
        return egui::ColorImage::new([0, 0], Vec::new());
    };
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h as usize {
        let r = &data[y * row as usize..][..w as usize * 4];
        for p in r.chunks_exact(4) {
            pixels.push(egui::Color32::from_rgba_premultiplied(p[order[0]], p[order[1]], p[order[2]], p[order[3]]));
        }
    }
    drop(data);
    buffer.unmap();
    egui::ColorImage::new([w as usize, h as usize], pixels)
}

/// Runs the app until it asks to close; returns the exit code.
pub fn run<A: eframe::App>(
    config: egui_wgpu::WgpuConfiguration,
    opts: Options,
    make: impl FnOnce(&egui::Context, Option<egui_wgpu::RenderState>) -> A,
    mut draw: impl FnMut(&mut A, &mut egui::Ui),
) -> i32 {
    let ctx = egui::Context::default();
    let rs = if opts.render {
        match render_state(&config) {
            Ok(rs) => Some(rs),
            Err(e) => {
                eprintln!("--headless: no GPU device without a window: {e}");
                return 1;
            }
        }
    } else {
        None
    };
    let atlas_device_limit = rs.as_ref().map(|rs| rs.device.limits().max_texture_dimension_2d as usize);
    let mut font_limit = None;
    let size = [opts.size[0].max(1), opts.size[1].max(1)];
    let frame = rs.as_ref().map(|rs| target(rs, size));
    let mut app = make(&ctx, rs.clone());
    let start = Instant::now();
    let period = Duration::from_secs_f64(1.0 / 60.0);
    let mut next = Instant::now();
    let mut events: Vec<egui::Event> = vec![egui::Event::WindowFocused(true)];
    loop {
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size[0] as f32, size[1] as f32),
            )),
            time: Some(start.elapsed().as_secs_f64()),
            predicted_dt: 1.0 / 60.0,
            max_texture_side: font_limit,
            focused: true,
            events: std::mem::take(&mut events),
            ..Default::default()
        };
        {
            let v = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
            v.native_pixels_per_point = Some(1.0);
            v.focused = Some(true);
            v.inner_rect = raw.screen_rect;
            v.outer_rect = raw.screen_rect;
            v.monitor_size = Some(egui::vec2(size[0] as f32, size[1] as f32));
        }
        app.raw_input_hook(&ctx, &mut raw);
        let mut out = ctx.run_ui(raw, |ui| {
            draw(&mut app, ui);
            // RawInput defaults to a 2048 atlas offscreen. Keep its packing
            // for small scenes, but grow to the device limit when epaint
            // would otherwise discard the full atlas and start over.
            if font_limit.is_none() {
                if let Some(limit) = atlas_device_limit {
                    if ctx.fonts(|fonts| {
                        fonts.options().max_texture_side < limit && fonts.font_atlas_fill_ratio() > 0.8
                    }) {
                        font_limit = Some(limit);
                    }
                }
            }
        });
        // (epaint's debug builds assert that a TexturesDelta was handled
        // before it is dropped: applied below where there is a GPU, and
        // there is nothing to apply it to without one)
        let mut textures_delta = std::mem::take(&mut out.textures_delta);
        let mut close = false;
        let mut shots = Vec::new();
        for (_, v) in out.viewport_output.iter() {
            for c in &v.commands {
                match c {
                    egui::ViewportCommand::Close => close = true,
                    egui::ViewportCommand::Screenshot(data) => shots.push(data.clone()),
                    _ => {}
                }
            }
        }
        let ppp = out.pixels_per_point;
        if let (Some(rs), Some(t)) = (rs.as_ref(), frame.as_ref()) {
            let jobs = ctx.tessellate(out.shapes, ppp);
            let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: size, pixels_per_point: ppp };
            let mut renderer = rs.renderer.write();
            for (id, deltas) in &textures_delta.set {
                for delta in deltas {
                    renderer.update_texture(&rs.device, &rs.queue, *id, delta);
                }
            }
            let mut enc = rs.device.create_command_encoder(&Default::default());
            let extra = renderer.update_buffers(&rs.device, &rs.queue, &mut enc, &jobs, &screen);
            {
                let pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("offscreen egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &t.view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                renderer.render(&mut pass.forget_lifetime(), &jobs, &screen);
            }
            rostudio_render::gpu_timing::submit(&rs.device, &rs.queue, "gpu: egui (offscreen)", extra.into_iter().chain([enc.finish()]));
            for id in &textures_delta.free {
                renderer.free_texture(id);
            }
            drop(renderer);
            if !shots.is_empty() {
                let image = Arc::new(read_back(rs, t, size));
                for user_data in shots {
                    events.push(egui::Event::Screenshot {
                        viewport_id: egui::ViewportId::ROOT,
                        user_data,
                        image: image.clone(),
                    });
                }
            } else {
                // (one frame in flight at most, as a presenting window)
                let _ = rs.device.poll(wgpu::PollType::wait_indefinitely());
            }
        } else {
            // No GPU: the harness gets an empty picture (it writes none).
            for user_data in shots {
                events.push(egui::Event::Screenshot {
                    viewport_id: egui::ViewportId::ROOT,
                    user_data,
                    image: Arc::new(egui::ColorImage::new([0, 0], Vec::new())),
                });
            }
        }
        textures_delta.clear();
        if close {
            app.on_exit();
            return 0;
        }
        if opts.paced {
            next += period;
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            } else if now - next > period * 4 {
                // (fell behind: don't run a burst of catch-up frames)
                next = now;
            }
        }
    }
}

/// The interactive window presents in mailbox mode (Settings > rostudio >
/// Performance > Presentation, `ROSTUDIO_PERF_PRESENT=fifo` forces Fifo).
pub fn interactive_mailbox() -> bool {
    rostudio_core::rostudio_settings::performance_value("present") != "fifo"
}

/// Default wgpu configuration shared across desktop, standalone player, and Android.
pub fn wgpu_options(bench_mode: bool) -> egui_wgpu::WgpuConfiguration {
    wgpu_options_with(bench_mode, egui_wgpu::WgpuSetup::CreateNew)
}

/// Builds the wgpu configuration and passes the assembled `WgpuSetupCreateNew`
/// through `finish` so platform hosts (such as custom Android Vulkan/Turnip setup)
/// can wrap or customize device creation.
pub fn wgpu_options_with(
    bench_mode: bool,
    finish: impl FnOnce(egui_wgpu::WgpuSetupCreateNew) -> egui_wgpu::WgpuSetup,
) -> egui_wgpu::WgpuConfiguration {
    let mut create_new = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    create_new.instance_descriptor.flags = egui_wgpu::wgpu::InstanceFlags::empty().with_env();
    create_new.power_preference = egui_wgpu::wgpu::PowerPreference::from_env()
        .unwrap_or(egui_wgpu::wgpu::PowerPreference::HighPerformance);

    #[cfg(target_os = "android")]
    {
        create_new.instance_descriptor.backends = egui_wgpu::wgpu::Backends::from_env()
            .unwrap_or(egui_wgpu::wgpu::Backends::VULKAN | egui_wgpu::wgpu::Backends::GL);
    }

    let base_descriptor = create_new.device_descriptor.clone();
    create_new.native_adapter_selector = Some(Arc::new(|adapters, surface| {
        rostudio_render::gpu_caps::rank_adapters(adapters, surface)
            .into_iter()
            .next()
            .ok_or_else(|| format!("no graphics adapter can draw to this window ({} found)", adapters.len()))
    }));
    create_new.device_descriptor = Arc::new(move |adapter| {
        let mut desc = base_descriptor(adapter);
        desc.required_limits = rostudio_render::gpu_caps::required_limits(&adapter.limits());
        let optional_features = egui_wgpu::wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
            | egui_wgpu::wgpu::Features::RG11B10UFLOAT_RENDERABLE;
        desc.required_features |= adapter.features() & optional_features;
        desc.required_features |= rostudio_render::gpu_timing::features(adapter.features());
        desc.required_features |= adapter.features() & egui_wgpu::wgpu::Features::PIPELINE_CACHE;
        if std::env::var("ROSTUDIO_GPU_MEMORY").ok().as_deref() != Some("performance") {
            desc.memory_hints = egui_wgpu::wgpu::MemoryHints::MemoryUsage;
        }
        desc
    });

    let uncapped = bench_mode || std::env::var_os("ROSTUDIO_CONTROL").is_some();
    egui_wgpu::WgpuConfiguration {
        wgpu_setup: finish(create_new),
        surface: egui_wgpu::SurfaceConfig {
            present_mode: present_mode(uncapped),
            desired_maximum_frame_latency: Some(frame_latency()),
        },
        ..Default::default()
    }
}

fn parse_present_mode_token(token: &str) -> Option<egui_wgpu::wgpu::PresentMode> {
    use egui_wgpu::wgpu::PresentMode;
    match token {
        "fifo" => Some(PresentMode::Fifo),
        "vsync" => Some(PresentMode::AutoVsync),
        "relaxed" => Some(PresentMode::FifoRelaxed),
        "mailbox" => Some(PresentMode::Mailbox),
        "immediate" => Some(PresentMode::Immediate),
        "novsync" => Some(PresentMode::AutoNoVsync),
        _ => None,
    }
}

fn explicit_present_preference() -> Option<String> {
    let raw = std::env::var("ROSTUDIO_PERF_PRESENT").ok().or_else(|| {
        rostudio_core::rostudio_settings::saved_value("present")
            .and_then(|val| val.as_str().map(str::to_owned))
    })?;
    let normalized = raw.trim().to_ascii_lowercase();
    (!normalized.is_empty()).then_some(normalized)
}

/// Resolves the swapchain `PresentMode` from environment overrides, saved
/// performance settings, Android PowerVR safety rules, and vsync preference.
pub fn present_mode(no_vsync: bool) -> egui_wgpu::wgpu::PresentMode {
    use egui_wgpu::wgpu::PresentMode;

    if let Ok(env_raw) = std::env::var("ROSTUDIO_PRESENT_MODE") {
        let env_norm = env_raw.trim().to_ascii_lowercase();
        if let Some(mode) = parse_present_mode_token(&env_norm) {
            return mode;
        }
    }

    if let Some(pref) = explicit_present_preference() {
        if let Some(mode) = parse_present_mode_token(&pref) {
            return mode;
        }
    }

    #[cfg(target_os = "android")]
    if is_android_powervr_gles() {
        return PresentMode::Fifo;
    }

    if no_vsync {
        return PresentMode::AutoNoVsync;
    }

    let setting = rostudio_core::rostudio_settings::performance_value("present");
    #[cfg(target_os = "android")]
    {
        return match setting {
            "fifo" | "vsync" => PresentMode::Fifo,
            "novsync" => PresentMode::AutoNoVsync,
            "immediate" => PresentMode::Immediate,
            "mailbox" => PresentMode::Mailbox,
            "relaxed" => PresentMode::FifoRelaxed,
            _ => PresentMode::AutoNoVsync,
        };
    }

    #[cfg(not(target_os = "android"))]
    match setting {
        "fifo" | "vsync" => PresentMode::AutoVsync,
        "novsync" => PresentMode::AutoNoVsync,
        "immediate" => PresentMode::Immediate,
        "mailbox" => PresentMode::Mailbox,
        _ if interactive_mailbox() => PresentMode::Mailbox,
        _ => PresentMode::AutoVsync,
    }
}

/// Detects PowerVR/MediaTek Android GLES/Vulkan devices that require Fifo and
/// single-frame swapchain latency for stability.
#[cfg(target_os = "android")]
fn is_android_powervr_gles() -> bool {
    const POWERVR_PATHS: &[&str] = &[
        "/vendor/lib64/egl/libGLES_powervr.so",
        "/vendor/lib64/hw/vulkan.powervr.so",
        "/vendor/lib64/hw/vulkan.mt6765.so",
        "/vendor/lib64/hw/vulkan.mt6762.so",
        "/vendor/lib64/hw/vulkan.mt6761.so",
        "/vendor/lib64/hw/vulkan.mt6739.so",
        "/vendor/lib64/hw/vulkan.mt8766.so",
        "/vendor/lib64/hw/vulkan.mt8768.so",
    ];
    if POWERVR_PATHS.iter().any(|p| std::path::Path::new(p).exists()) {
        return true;
    }
    extern "C" {
        fn __system_property_get(
            name: *const std::os::raw::c_char,
            value: *mut std::os::raw::c_char,
        ) -> std::os::raw::c_int;
    }
    const PROPS: &[&str] = &[
        "ro.hardware.egl",
        "ro.hardware.vulkan",
        "ro.board.platform",
        "ro.hardware",
        "ro.soc.model",
    ];
    const TOKENS: &[&str] = &[
        "powervr", "rogue", "imagination", "ge8320", "ge8300", "ge8100", "gm9446",
        "bxm", "dxt",
        "mt6765", "mt6762", "mt6761", "mt6739", "mt8766", "mt8768",
    ];
    for prop in PROPS {
        let Ok(c_name) = std::ffi::CString::new(*prop) else { continue };
        let mut buf = [0u8; 92];
        let n = unsafe {
            __system_property_get(c_name.as_ptr(), buf.as_mut_ptr() as *mut std::os::raw::c_char)
        };
        if n > 0 {
            let val = String::from_utf8_lossy(&buf[..n as usize]).to_ascii_lowercase();
            if TOKENS.iter().any(|t| val.contains(t)) {
                return true;
            }
        }
    }
    false
}

/// Desired swapchain frame latency (clamped to 1..=3, overridable via
/// `ROSTUDIO_FRAME_LATENCY`). Defaults to 2 on standard Android devices to
/// avoid compositor double-buffer stalls, and 1 on desktop or PowerVR Android.
pub fn frame_latency() -> u32 {
    #[cfg(target_os = "android")]
    let baseline = if is_android_powervr_gles() { 1 } else { 2 };
    #[cfg(not(target_os = "android"))]
    let baseline = 1;

    std::env::var("ROSTUDIO_FRAME_LATENCY")
        .ok()
        .and_then(|raw| raw.trim().parse::<u32>().ok())
        .map_or(baseline, |value| value.clamp(1, 3))
}
