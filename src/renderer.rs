//! Which GPU API draws the window. OpenGL unless the user picks wgpu (Vulkan; Metal on
//! macOS) in Settings › Window. The UI is a few thousand 2D triangles that only redraw
//! when something changes, so wgpu brings no visible speedup here, and it was measured
//! at about three times the memory and five times the video memory (issue #42). It's
//! there for drivers whose OpenGL misdraws, or for whoever prefers it.

use std::path::Path;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Renderer {
    OpenGl,
    Wgpu,
}

static ACTIVE: OnceLock<Renderer> = OnceLock::new();
const PENDING: &str = "renderer_pending";

/// The saved choice; wgpu falls back to OpenGL when no adapter for it answers, or when
/// the previous wgpu launch crashed before drawing its first frame (issue #54).
pub fn init(data_dir: &Path) -> Renderer {
    let r = resolve_for_launch(data_dir, available);
    let _ = ACTIVE.set(r);
    r
}

fn resolve_for_launch(data_dir: &Path, probe: impl FnOnce() -> bool) -> Renderer {
    let mut r = load(data_dir);
    let pending = data_dir.join(PENDING);
    if r == Renderer::Wgpu {
        if pending.exists() {
            log::warn!("renderer: previous {} launch did not complete; reverting to OpenGL", api_name());
            let _ = std::fs::remove_file(&pending);
            let _ = save(data_dir, Renderer::OpenGl);
            r = Renderer::OpenGl;
        } else if !probe() {
            log::warn!("renderer: no {} adapter; drawing with OpenGL", api_name());
            r = Renderer::OpenGl;
        } else {
            let _ = std::fs::create_dir_all(data_dir);
            let _ = std::fs::write(&pending, "1");
        }
    } else if pending.exists() {
        let _ = std::fs::remove_file(&pending);
    }
    r
}

/// Called once the first UI frame renders, clearing the startup crash-guard sentinel.
pub fn mark_healthy(data_dir: &Path) {
    let pending = data_dir.join(PENDING);
    if pending.exists() {
        let _ = std::fs::remove_file(pending);
    }
}

/// The renderer this run draws with.
pub fn active() -> Renderer {
    *ACTIVE.get_or_init(|| Renderer::OpenGl)
}

pub fn load(data_dir: &Path) -> Renderer {
    match std::fs::read_to_string(data_dir.join("renderer")).unwrap_or_default().trim() {
        "wgpu" => Renderer::Wgpu,
        _ => Renderer::OpenGl,
    }
}

pub fn save(data_dir: &Path, r: Renderer) -> std::io::Result<()> {
    std::fs::write(data_dir.join("renderer"), if r == Renderer::Wgpu { "wgpu" } else { "opengl" })
}

/// The API wgpu draws through here.
pub fn api_name() -> &'static str {
    if cfg!(target_os = "macos") { "Metal" } else { "Vulkan" }
}

pub fn backends() -> wgpu::Backends {
    if cfg!(target_os = "macos") { wgpu::Backends::METAL } else { wgpu::Backends::VULKAN }
}

/// eframe's wgpu settings: only [`backends`], so "Vulkan" never quietly means DX12 or GL.
pub fn wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = backends();
    eframe::egui_wgpu::WgpuConfiguration { wgpu_setup: eframe::egui_wgpu::WgpuSetup::CreateNew(setup), ..Default::default() }
}

fn available() -> bool {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = backends();
    let instance = wgpu::Instance::new(desc);
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().build() else { return false };
    let adapter = rt.block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()));
    adapter.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wgpu_crash_guard_reverts_to_opengl_after_failed_start() {
        let dir = std::env::temp_dir().join(format!("bitchord-renderer-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        save(&dir, Renderer::Wgpu).unwrap();

        // First launch writes the pending sentinel and proceeds with Wgpu.
        assert_eq!(resolve_for_launch(&dir, || true), Renderer::Wgpu);
        assert!(dir.join(PENDING).exists());

        // Simulate a hard crash before mark_healthy: next launch must revert to OpenGL.
        assert_eq!(resolve_for_launch(&dir, || true), Renderer::OpenGl);
        assert_eq!(load(&dir), Renderer::OpenGl);
        assert!(!dir.join(PENDING).exists());

        // Healthy start clears the sentinel so subsequent launches stay on Wgpu.
        save(&dir, Renderer::Wgpu).unwrap();
        assert_eq!(resolve_for_launch(&dir, || true), Renderer::Wgpu);
        mark_healthy(&dir);
        assert!(!dir.join(PENDING).exists());
        assert_eq!(resolve_for_launch(&dir, || true), Renderer::Wgpu);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
