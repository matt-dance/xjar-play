// SPDX-License-Identifier: GPL-3.0-only
//! Packs egui `FullOutput` (texture deltas + tessellated meshes) into stable flat buffers for D3D11.

use egui::epaint::{ImageData, Primitive};
use egui::{ClippedPrimitive, TextureId, TexturesDelta};

use crate::ffi_types::{XjarFrame, XjarMesh, XjarTextureDelta, XjarVertex};

fn texture_id_u64(id: TextureId) -> u64 {
    match id {
        TextureId::Managed(v) => v,
        TextureId::User(v) => (1u64 << 63) | v,
    }
}

struct OwnedTextureUpload {
    id: u64,
    width: u32,
    height: u32,
    pos_x: u32,
    pos_y: u32,
    is_partial: bool,
    rgba: Vec<u8>,
}

struct OwnedMesh {
    texture_id: u64,
    clip_min_x: f32,
    clip_min_y: f32,
    clip_max_x: f32,
    clip_max_y: f32,
    vertices: Vec<XjarVertex>,
    indices: Vec<u32>,
}

/// Reusable frame staging buffers that back the pointers in `XjarFrame` until the next `pack()`.
#[derive(Default)]
pub struct FramePacker {
    uploads: Vec<OwnedTextureUpload>,
    textures_set: Vec<XjarTextureDelta>,
    textures_free: Vec<u64>,
    owned_meshes: Vec<OwnedMesh>,
    meshes: Vec<XjarMesh>,
}

impl FramePacker {
    pub fn pack(
        &mut self,
        textures_delta: &mut TexturesDelta,
        primitives: &[ClippedPrimitive],
        pixels_per_point: f32,
        out: &mut XjarFrame,
    ) {
        self.uploads.clear();
        self.textures_set.clear();
        self.textures_free.clear();
        self.owned_meshes.clear();
        self.meshes.clear();

        for (id, deltas) in &textures_delta.set {
            for delta in deltas {
                let (width, height, rgba) = match &delta.image {
                    ImageData::Color(color) => {
                        let mut buf = Vec::with_capacity(color.pixels.len() * 4);
                        for px in &color.pixels {
                            buf.extend_from_slice(&px.to_array());
                        }
                        (color.size[0] as u32, color.size[1] as u32, buf)
                    }
                };
                let (pos_x, pos_y, is_partial) = match delta.pos {
                    Some([x, y]) => (x as u32, y as u32, true),
                    None => (0, 0, false),
                };
                self.uploads.push(OwnedTextureUpload {
                    id: texture_id_u64(*id),
                    width,
                    height,
                    pos_x,
                    pos_y,
                    is_partial,
                    rgba,
                });
            }
        }

        // Build C pointer table after `uploads` stops reallocating.
        for u in &self.uploads {
            self.textures_set.push(XjarTextureDelta {
                id: u.id,
                width: u.width,
                height: u.height,
                pos_x: u.pos_x,
                pos_y: u.pos_y,
                is_partial: u.is_partial,
                rgba_data: u.rgba.as_ptr(),
                rgba_len: u.rgba.len(),
            });
        }

        for id in &textures_delta.free {
            self.textures_free.push(texture_id_u64(*id));
        }

        // epaint 0.37 asserts that all texture deltas were consumed before drop.
        textures_delta.clear();

        let ppp = pixels_per_point.max(0.01);
        for clipped in primitives {
            if let Primitive::Mesh(mesh) = &clipped.primitive {
                if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                    continue;
                }
                let mut vertices = Vec::with_capacity(mesh.vertices.len());
                for v in &mesh.vertices {
                    let c = v.color.to_array();
                    vertices.push(XjarVertex {
                        pos_x: v.pos.x * ppp,
                        pos_y: v.pos.y * ppp,
                        uv_x: v.uv.x,
                        uv_y: v.uv.y,
                        r: c[0],
                        g: c[1],
                        b: c[2],
                        a: c[3],
                    });
                }
                self.owned_meshes.push(OwnedMesh {
                    texture_id: texture_id_u64(mesh.texture_id),
                    clip_min_x: (clipped.clip_rect.min.x * ppp).max(0.0),
                    clip_min_y: (clipped.clip_rect.min.y * ppp).max(0.0),
                    clip_max_x: (clipped.clip_rect.max.x * ppp).max(0.0),
                    clip_max_y: (clipped.clip_rect.max.y * ppp).max(0.0),
                    vertices,
                    indices: mesh.indices.clone(),
                });
            }
        }

        for m in &self.owned_meshes {
            self.meshes.push(XjarMesh {
                texture_id: m.texture_id,
                clip_min_x: m.clip_min_x,
                clip_min_y: m.clip_min_y,
                clip_max_x: m.clip_max_x,
                clip_max_y: m.clip_max_y,
                vertices: m.vertices.as_ptr(),
                vertex_count: m.vertices.len() as u32,
                indices: m.indices.as_ptr(),
                index_count: m.indices.len() as u32,
            });
        }

        out.textures_set = if self.textures_set.is_empty() {
            std::ptr::null()
        } else {
            self.textures_set.as_ptr()
        };
        out.textures_set_count = self.textures_set.len();
        out.textures_free = if self.textures_free.is_empty() {
            std::ptr::null()
        } else {
            self.textures_free.as_ptr()
        };
        out.textures_free_count = self.textures_free.len();
        out.meshes = if self.meshes.is_empty() {
            std::ptr::null()
        } else {
            self.meshes.as_ptr()
        };
        out.mesh_count = self.meshes.len();
    }
}
