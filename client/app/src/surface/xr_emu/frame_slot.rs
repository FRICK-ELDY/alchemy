//! Emulator eye render targets + side-by-side present slot (zero-copy plan A).
//!
//! Guarantees: publish slot index only after `queue.submit`; Desktop reads the
//! latest completed SBS view without locking the XR thread.
//! Non-guarantees: tear-free present under extreme Desktop stall (triple-buffer mitigates).

use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::Result;

use crate::scene::create_depth_view;

const SLOT_NONE: u32 = u32::MAX;

struct EmuSlot {
    left_color: wgpu::Texture,
    left_color_view: wgpu::TextureView,
    left_depth_view: wgpu::TextureView,
    right_color: wgpu::Texture,
    right_color_view: wgpu::TextureView,
    right_depth_view: wgpu::TextureView,
    sbs: wgpu::Texture,
    sbs_view: wgpu::TextureView,
}

/// Triple-buffered stereo frames shared with Desktop blit.
pub struct EmuFrameSlot {
    slots: Vec<EmuSlot>,
    latest: AtomicU32,
    write_cursor: AtomicU32,
    eye_w: u32,
    eye_h: u32,
}

pub struct EmuWriteTargets<'a> {
    pub idx: u32,
    pub left_color: &'a wgpu::TextureView,
    pub left_depth: &'a wgpu::TextureView,
    pub right_color: &'a wgpu::TextureView,
    pub right_depth: &'a wgpu::TextureView,
}

impl EmuFrameSlot {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        eye_w: u32,
        eye_h: u32,
        slot_count: usize,
    ) -> Result<Self> {
        let eye_w = eye_w.max(1);
        let eye_h = eye_h.max(1);
        let n = slot_count.clamp(2, 3);
        let mut slots = Vec::with_capacity(n);
        for i in 0..n {
            slots.push(EmuSlot::create(device, format, eye_w, eye_h, i)?);
        }
        Ok(Self {
            slots,
            latest: AtomicU32::new(SLOT_NONE),
            write_cursor: AtomicU32::new(0),
            eye_w,
            eye_h,
        })
    }

    /// Begin writing the next slot (`&self` — cursor is atomic).
    pub fn begin_write(&self) -> EmuWriteTargets<'_> {
        let idx = self.write_cursor.fetch_add(1, Ordering::Relaxed) % self.slots.len() as u32;
        let slot = &self.slots[idx as usize];
        EmuWriteTargets {
            idx,
            left_color: &slot.left_color_view,
            left_depth: &slot.left_depth_view,
            right_color: &slot.right_color_view,
            right_depth: &slot.right_depth_view,
        }
    }

    pub fn copy_eyes_to_sbs(&self, encoder: &mut wgpu::CommandEncoder, idx: u32) {
        let slot = &self.slots[idx as usize];
        let extent = wgpu::Extent3d {
            width: self.eye_w,
            height: self.eye_h,
            depth_or_array_layers: 1,
        };
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &slot.left_color,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &slot.sbs,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            extent,
        );
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &slot.right_color,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &slot.sbs,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: self.eye_w,
                    y: 0,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            extent,
        );
    }

    pub fn publish(&self, idx: u32) {
        self.latest.store(idx, Ordering::Release);
    }

    /// Desktop: latest completed SBS view, if any.
    pub fn latest_sbs_view(&self) -> Option<&wgpu::TextureView> {
        let idx = self.latest.load(Ordering::Acquire);
        if idx == SLOT_NONE {
            return None;
        }
        self.slots.get(idx as usize).map(|s| &s.sbs_view)
    }

    pub fn eye_size(&self) -> (u32, u32) {
        (self.eye_w, self.eye_h)
    }

    /// Latest published left/right color textures (for PNG capture readback).
    pub fn latest_eye_textures(&self) -> Option<(&wgpu::Texture, &wgpu::Texture)> {
        let idx = self.latest.load(Ordering::Acquire);
        if idx == SLOT_NONE {
            return None;
        }
        self.slots
            .get(idx as usize)
            .map(|s| (&s.left_color, &s.right_color))
    }
}

impl EmuSlot {
    fn create(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        eye_w: u32,
        eye_h: u32,
        index: usize,
    ) -> Result<Self> {
        let (left_color, left_color_view) =
            make_color(device, format, eye_w, eye_h, &format!("emu-left-{index}"))?;
        let left_depth_view = create_depth_view(device, eye_w, eye_h);
        let (right_color, right_color_view) =
            make_color(device, format, eye_w, eye_h, &format!("emu-right-{index}"))?;
        let right_depth_view = create_depth_view(device, eye_w, eye_h);
        let sbs = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(&format!("emu-sbs-{index}")),
            size: wgpu::Extent3d {
                width: eye_w.saturating_mul(2).max(1),
                height: eye_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let sbs_view = sbs.create_view(&wgpu::TextureViewDescriptor::default());
        Ok(Self {
            left_color,
            left_color_view,
            left_depth_view,
            right_color,
            right_color_view,
            right_depth_view,
            sbs,
            sbs_view,
        })
    }
}

fn make_color(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    eye_w: u32,
    eye_h: u32,
    label: &str,
) -> Result<(wgpu::Texture, wgpu::TextureView)> {
    let color = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: eye_w,
            height: eye_h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = color.create_view(&wgpu::TextureViewDescriptor::default());
    Ok((color, view))
}
