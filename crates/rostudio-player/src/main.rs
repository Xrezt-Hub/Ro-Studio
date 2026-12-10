#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[global_allocator]
static ALLOC: rostudio_core::profiler::alloc::CountingAlloc = rostudio_core::profiler::alloc::CountingAlloc;

fn main() -> eframe::Result<()> {
    rostudio_core::profiler::alloc::CountingAlloc::mark_installed();
    rostudio_player::player_app::run()
}
