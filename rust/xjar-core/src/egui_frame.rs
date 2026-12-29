// SPDX-License-Identifier: GPL-3.0-only
//! Zero-allocation flat-buffer packer for egui `FullOutput` with cached rebinding for idle overlays.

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

struct MeshSpan {
    texture_id: u64,
    clip_min_x: f32,
    clip_min_y: f32,
    clip_max_x: f32,
    clip_max_y: f32,
    vertex_start: usize,
    vertex_count: u32,
    index_start: usize,
    index_count: u32,
}

/// Reusable flat staging buffers that back `XjarFrame` pointers without per-frame heap churn.
#[derive(Default)]
pub struct FramePacker {
    uploads: Vec<OwnedTextureUpload>,
    textures_set: Vec<XjarTextureDelta>,
    textures_free: Vec<u64>,
    vertices: Vec<XjarVertex>,
    indices: Vec<u32>,
    spans: Vec<MeshSpan>,
    meshes: Vec<XjarMesh>,
}

impl FramePacker {
    pub fn clear(&mut self) {
        self.uploads.clear();
        self.textures_set.clear();
        self.textures_free.clear();
        self.vertices.clear();
        self.indices.clear();
        self.spans.clear();
        self.meshes.clear();
    }

    /// Re-attaches the previous frame's packed meshes with zero texture deltas so unchanged
    /// in-stream overlays skip `egui` layout, tessellation, and vertex packing completely.
    pub fn rebind_cached(&mut self, out: &mut XjarFrame) -> bool {
        if self.meshes.is_empty() {
            return false;
        }
        self.uploads.clear();
        self.textures_set.clear();
        self.textures_free.clear();
        out.textures_set = std::ptr::null();
        out.textures_set_count = 0;
        out.textures_free = std::ptr::null();
        out.textures_free_count = 0;
        out.meshes = self.meshes.as_ptr();
        out.mesh_count = self.meshes.len();
        true
    }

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
        self.vertices.clear();
        self.indices.clear();
        self.spans.clear();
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
                let vertex_start = self.vertices.len();
                let index_start = self.indices.len();
                for v in &mesh.vertices {
                    let c = v.color.to_array();
                    self.vertices.push(XjarVertex {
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
                self.indices.extend_from_slice(&mesh.indices);
                self.spans.push(MeshSpan {
                    texture_id: texture_id_u64(mesh.texture_id),
                    clip_min_x: (clipped.clip_rect.min.x * ppp).max(0.0),
                    clip_min_y: (clipped.clip_rect.min.y * ppp).max(0.0),
                    clip_max_x: (clipped.clip_rect.max.x * ppp).max(0.0),
                    clip_max_y: (clipped.clip_rect.max.y * ppp).max(0.0),
                    vertex_start,
                    vertex_count: mesh.vertices.len() as u32,
                    index_start,
                    index_count: mesh.indices.len() as u32,
                });
            }
        }

        // Build C pointer table after `vertices` and `indices` stop reallocating.
        for s in &self.spans {
            self.meshes.push(XjarMesh {
                texture_id: s.texture_id,
                clip_min_x: s.clip_min_x,
                clip_min_y: s.clip_min_y,
                clip_max_x: s.clip_max_x,
                clip_max_y: s.clip_max_y,
                vertices: self.vertices[s.vertex_start..].as_ptr(),
                vertex_count: s.vertex_count,
                indices: self.indices[s.index_start..].as_ptr(),
                index_count: s.index_count,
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::Vertex;
    use egui::{Color32, Mesh, Rect, pos2};

    #[test]
    fn rebind_cached_preserves_flat_mesh_pointers_without_textures() {
        let mut packer = FramePacker::default();
        let mut empty_frame = XjarFrame::default();
        assert!(!packer.rebind_cached(&mut empty_frame));

        let mut mesh = Mesh::default();
        mesh.vertices.push(Vertex { pos: pos2(0.0, 0.0), uv: pos2(0.0, 0.0), color: Color32::WHITE });
        mesh.vertices.push(Vertex { pos: pos2(10.0, 0.0), uv: pos2(1.0, 0.0), color: Color32::WHITE });
        mesh.vertices.push(Vertex { pos: pos2(0.0, 10.0), uv: pos2(0.0, 1.0), color: Color32::WHITE });
        mesh.indices.extend_from_slice(&[0, 1, 2]);
        let primitives = vec![ClippedPrimitive {
            clip_rect: Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0)),
            primitive: Primitive::Mesh(mesh),
        }];
        let mut delta = TexturesDelta::default();
        let mut frame = XjarFrame::default();
        packer.pack(&mut delta, &primitives, 2.0, &mut frame);
        assert_eq!(frame.mesh_count, 1);

        let mut cached = XjarFrame::default();
        assert!(packer.rebind_cached(&mut cached));
        assert_eq!(cached.mesh_count, 1);
        assert_eq!(cached.textures_set_count, 0);
        assert_eq!(cached.textures_free_count, 0);
        assert_eq!(cached.meshes, frame.meshes);
        unsafe {
            assert_eq!((*cached.meshes).vertex_count, 3);
            assert_eq!((*cached.meshes).index_count, 3);
            assert_eq!((*(*cached.meshes).vertices.add(1)).pos_x, 20.0);
        }

        packer.clear();
        assert!(!packer.rebind_cached(&mut cached));
    }
}
