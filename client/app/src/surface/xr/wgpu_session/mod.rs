//! OpenXR session via wgpu: SceneGpu dual-eye + overlays（x0051/x0052 既定経路）.
//!
//! Guarantees: acquire → SceneGpu frame-start sync (material/light/Dual-AST) + dual-eye + overlays
//! → release without CPU GPU-idle wait → project;
//! drop 順: `render_models.clear` → aim/view/stage Spaces → overlays →
//! **spatial_lens_gpu** → scene/depth → swapchain/textures → frame_stream/wait →
//! session → bridge（wgpu 利用者が bridge/VkDevice より先; EXT/Space は session より先）;
//! `frame_stream.begin` 後は成功／失敗／panic とも `end` 必須;
//! frame logic via [`super::core::XrFrameCore`] (x0120); OpenXR I/O stays here;
//! x0053: `!vr_active` → wait/begin/end_empty（session 維持・Intent 全ゼロ化して移譲）;
//! Zenoh は受け取らない（Desktop 正本。leave / host shutdown は PresentationGate 経由）.
//! Non-guarantees: multiview; Bevy; CompositionLayerQuad; VD presence.

mod bindings;
mod loop_run;
mod render;

pub use loop_run::run_session;
