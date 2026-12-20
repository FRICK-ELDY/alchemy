//! OpenXR FFI calls for `XR_EXT_render_model` and `XR_EXT_interaction_render_model`.
//!
//! Guarantees: two-call buffer sizing, decode input budget check before GLB allocation,
//! and handle destruction on every error/early-return path.
//! Non-guarantees: throttling, caching, or per-frame pose polling (see [`super::cache`]).

use std::ptr;

use anyhow::{bail, Context, Result};
use glam::Mat4;
use openxr as xr;
use openxr::sys;
use openxr::sys::Handle as _;

use crate::mesh::load_textured_rigged_from_glb;

use super::cache::ControllerModel;

pub(super) unsafe fn enumerate_ids<G>(
    session: &xr::Session<G>,
    irm: &xr::raw::InteractionRenderModelEXT,
) -> Result<Vec<sys::RenderModelIdEXT>> {
    let info = sys::InteractionRenderModelIdsEnumerateInfoEXT {
        ty: sys::InteractionRenderModelIdsEnumerateInfoEXT::TYPE,
        next: ptr::null(),
    };
    let mut count = 0u32;
    // Safety: session + extension enabled; two-call idiom.
    let r = unsafe {
        (irm.enumerate_interaction_render_model_ids)(
            session.as_raw(),
            &info,
            0,
            &mut count,
            ptr::null_mut(),
        )
    };
    if r.into_raw() < 0 {
        bail!("enumerate_interaction_render_model_ids(count): {r:?}");
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut ids = vec![sys::RenderModelIdEXT::from_raw(0); count as usize];
    // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
    let r = unsafe {
        (irm.enumerate_interaction_render_model_ids)(
            session.as_raw(),
            &info,
            count,
            &mut count,
            ids.as_mut_ptr(),
        )
    };
    if r.into_raw() < 0 {
        bail!("enumerate_interaction_render_model_ids: {r:?}");
    }
    ids.truncate(count as usize);
    Ok(ids)
}

pub(super) unsafe fn load_one<G>(
    session: &xr::Session<G>,
    rm: &xr::raw::RenderModelEXT,
    id: sys::RenderModelIdEXT,
) -> Result<Option<ControllerModel>> {
    let create_info = sys::RenderModelCreateInfoEXT {
        ty: sys::RenderModelCreateInfoEXT::TYPE,
        next: ptr::null(),
        render_model_id: id,
        gltf_extension_count: 0,
        gltf_extensions: ptr::null(),
    };
    let mut handle = sys::RenderModelEXT::NULL;
    // Safety: session + EXT enabled; new handle destroyed on all error returns below.
    let r = unsafe { (rm.create_render_model)(session.as_raw(), &create_info, &mut handle) };
    if r.into_raw() < 0 {
        bail!("xrCreateRenderModelEXT: {r:?}");
    }

    let props_info = sys::RenderModelPropertiesGetInfoEXT {
        ty: sys::RenderModelPropertiesGetInfoEXT::TYPE,
        next: ptr::null(),
    };
    let mut props = sys::RenderModelPropertiesEXT {
        ty: sys::RenderModelPropertiesEXT::TYPE,
        next: ptr::null_mut(),
        cache_id: sys::UuidEXT { data: [0; 16] },
        animatable_node_count: 0,
    };
    // Safety: handle valid for this session; output buffer capacity matches prior count query.
    let r = unsafe { (rm.get_render_model_properties)(handle, &props_info, &mut props) };
    if r == sys::Result::ERROR_RENDER_MODEL_ASSET_UNAVAILABLE_EXT {
        // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
        unsafe {
            let _ = (rm.destroy_render_model)(handle);
        }
        return Ok(None);
    }
    if r.into_raw() < 0 {
        // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
        unsafe {
            let _ = (rm.destroy_render_model)(handle);
        }
        bail!("xrGetRenderModelPropertiesEXT: {r:?}");
    }

    let anim_count = props.animatable_node_count as usize;
    let (glb, anim_names) =
        // Safety: session + EXT function pointers valid; callee destroys handles on failure.
        match unsafe { fetch_glb_and_names(session, rm, props.cache_id, anim_count) } {
            Ok(v) => v,
            Err(err) => {
                // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
                unsafe {
                    let _ = (rm.destroy_render_model)(handle);
                }
                return Err(err);
            }
        };

    let name_refs: Vec<&str> = anim_names.iter().map(String::as_str).collect();
    let mesh = match load_textured_rigged_from_glb(&glb, &name_refs) {
        Ok(m) => m,
        Err(err) => {
            // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
            unsafe {
                let _ = (rm.destroy_render_model)(handle);
            }
            return Err(err).context("rig controller GLB");
        }
    };

    let space_info = sys::RenderModelSpaceCreateInfoEXT {
        ty: sys::RenderModelSpaceCreateInfoEXT::TYPE,
        next: ptr::null(),
        render_model: handle,
    };
    let mut space_handle = sys::Space::NULL;
    let r =
        // Safety: session + EXT enabled; new handle destroyed on all error returns below.
        unsafe { (rm.create_render_model_space)(session.as_raw(), &space_info, &mut space_handle) };
    if r.into_raw() < 0 {
        // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
        unsafe {
            let _ = (rm.destroy_render_model)(handle);
        }
        bail!("xrCreateRenderModelSpaceEXT: {r:?}");
    }

    // Safety: space created for this session.
    let space = unsafe { xr::Space::reference_from_raw(session.clone(), space_handle) };

    let node_states = vec![
        sys::RenderModelNodeStateEXT {
            node_pose: sys::Posef::IDENTITY,
            is_visible: sys::TRUE,
        };
        anim_count
    ];
    let node_len = mesh.nodes.len();

    Ok(Some(ControllerModel {
        id,
        handle,
        space,
        mesh,
        node_states,
        worlds: vec![Mat4::IDENTITY; node_len],
        visible: vec![true; node_len],
    }))
}

unsafe fn fetch_glb_and_names<G>(
    session: &xr::Session<G>,
    rm: &xr::raw::RenderModelEXT,
    cache_id: sys::UuidEXT,
    anim_count: usize,
) -> Result<(Vec<u8>, Vec<String>)> {
    let create_info = sys::RenderModelAssetCreateInfoEXT {
        ty: sys::RenderModelAssetCreateInfoEXT::TYPE,
        next: ptr::null(),
        cache_id,
    };
    let mut asset = sys::RenderModelAssetEXT::NULL;
    // Safety: session + EXT enabled; new handle destroyed on all error returns below.
    let r = unsafe { (rm.create_render_model_asset)(session.as_raw(), &create_info, &mut asset) };
    if r == sys::Result::ERROR_RENDER_MODEL_ASSET_UNAVAILABLE_EXT {
        bail!("render model asset unavailable");
    }
    if r.into_raw() < 0 {
        bail!("xrCreateRenderModelAssetEXT: {r:?}");
    }

    let get_info = sys::RenderModelAssetDataGetInfoEXT {
        ty: sys::RenderModelAssetDataGetInfoEXT::TYPE,
        next: ptr::null(),
    };
    let mut data = sys::RenderModelAssetDataEXT {
        ty: sys::RenderModelAssetDataEXT::TYPE,
        next: ptr::null_mut(),
        buffer_capacity_input: 0,
        buffer_count_output: 0,
        buffer: ptr::null_mut(),
    };
    // Safety: handle valid for this session; output buffer capacity matches prior count query.
    let r = unsafe { (rm.get_render_model_asset_data)(asset, &get_info, &mut data) };
    if r.into_raw() < 0 {
        // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
        unsafe {
            let _ = (rm.destroy_render_model_asset)(asset);
        }
        bail!("xrGetRenderModelAssetDataEXT(size): {r:?}");
    }
    let size = data.buffer_count_output as usize;
    if size == 0 {
        // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
        unsafe {
            let _ = (rm.destroy_render_model_asset)(asset);
        }
        bail!("render model GLB size is 0");
    }
    // x0085: enforce decode input budget before allocating the GLB buffer.
    if let Err(err) =
        crate::asset_decode_budget::AssetDecodeBudget::standard().check_input_bytes(size)
    {
        // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
        unsafe {
            let _ = (rm.destroy_render_model_asset)(asset);
        }
        return Err(err).context("render model GLB exceeds decode input budget");
    }
    let mut buf = vec![0u8; size];
    data.buffer_capacity_input = size as u32;
    data.buffer = buf.as_mut_ptr();
    // Safety: handle valid for this session; output buffer capacity matches prior count query.
    let r = unsafe { (rm.get_render_model_asset_data)(asset, &get_info, &mut data) };
    if r.into_raw() < 0 {
        // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
        unsafe {
            let _ = (rm.destroy_render_model_asset)(asset);
        }
        bail!("xrGetRenderModelAssetDataEXT: {r:?}");
    }
    buf.truncate(data.buffer_count_output as usize);

    let names = if anim_count == 0 {
        Vec::new()
    } else {
        // Safety: session + EXT function pointers valid; callee destroys handles on failure.
        match unsafe { read_animatable_names(rm, asset, anim_count) } {
            Ok(n) => n,
            Err(err) => {
                // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
                unsafe {
                    let _ = (rm.destroy_render_model_asset)(asset);
                }
                return Err(err);
            }
        }
    };

    // Safety: Vulkan/OpenXR call on handles owned by this function; see paired create/destroy.
    unsafe {
        let _ = (rm.destroy_render_model_asset)(asset);
    }
    Ok((buf, names))
}

unsafe fn read_animatable_names(
    rm: &xr::raw::RenderModelEXT,
    asset: sys::RenderModelAssetEXT,
    anim_count: usize,
) -> Result<Vec<String>> {
    let mut node_props = vec![
        sys::RenderModelAssetNodePropertiesEXT {
            unique_name: [0; 64]
        };
        anim_count
    ];
    let props_info = sys::RenderModelAssetPropertiesGetInfoEXT {
        ty: sys::RenderModelAssetPropertiesGetInfoEXT::TYPE,
        next: ptr::null(),
    };
    let mut properties = sys::RenderModelAssetPropertiesEXT {
        ty: sys::RenderModelAssetPropertiesEXT::TYPE,
        next: ptr::null_mut(),
        node_property_count: anim_count as u32,
        node_properties: node_props.as_mut_ptr(),
    };
    // Safety: asset valid; node_property_count == animatableNodeCount.
    let r = unsafe { (rm.get_render_model_asset_properties)(asset, &props_info, &mut properties) };
    if r.into_raw() < 0 {
        bail!("xrGetRenderModelAssetPropertiesEXT: {r:?}");
    }

    let mut names = Vec::with_capacity(anim_count);
    for p in &node_props {
        let bytes: Vec<u8> = p
            .unique_name
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8)
            .collect();
        names.push(String::from_utf8(bytes).context("animatable node name is not UTF-8")?);
    }
    Ok(names)
}
