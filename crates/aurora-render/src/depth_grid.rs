//! The picture's depth at a grid of points, read back without waiting for the
//! GPU (Aurora's own): what Distance Bands finds its distances from. The
//! frame that asks copies the texels in one compute pass, a later frame's
//! result carries them (`FrameParams::depth_grid`).

use crate::compute_modules::ComputeModules;
use crate::curvature::Curvature;
use crate::pick::PickPixel;
use crate::pipeline_cache::CachedPipelines;
use glam::{Mat4, Vec3};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// The most points along one side of the grid.
pub const MAX_SIDE: u32 = 16;
/// Points of their own at the centre of the picture (3 x 3), read whatever the
/// grid's size.
pub const CENTRE_POINTS: usize = 9;

pub(crate) const SHADER: &str = r#"
@group(0) @binding(0) var depth: texture_depth_2d;
// x: points along a side, yz: the depth's size
@group(0) @binding(1) var<uniform> grid: vec4<u32>;
@group(0) @binding(2) var<storage, read_write> out: array<f32, 265>;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x == 0u && id.y == 0u) {
        let step = i32(grid.z / 32u);
        for (var k = 0; k < 9; k++) {
            let pixel = vec2<i32>(grid.yz / 2u) + (vec2<i32>(k % 3, k / 3) - 1) * step;
            out[256 + k] = textureLoad(depth, pixel, 0);
        }
    }
    if (id.x >= grid.x || id.y >= grid.x) { return; }
    let pixel = (id.xy * 2u + 1u) * grid.yz / (2u * grid.x);
    out[id.y * grid.x + id.x] = textureLoad(depth, vec2<i32>(pixel), 0);
}
"#;

const BYTES: u64 = ((MAX_SIDE * MAX_SIDE) as u64 + CENTRE_POINTS as u64) * 4;
/// Readings in flight; one more is not taken.
const SLOTS: usize = 2;
const IDLE: u8 = 0;
const MAPPED: u8 = 1;
const FAILED: u8 = 2;

/// A grid read back, with the camera of the frame it was taken from.
#[derive(Clone, Debug)]
pub struct DepthGrid {
    /// Points along a side.
    pub side: u32,
    /// The camera the frame was drawn from.
    pub camera: Vec3,
    width: u32,
    height: u32,
    inv_view_proj: Mat4,
    curvature: Curvature,
    /// Reverse-Z depths, row by row from the top left; 0 where nothing was
    /// drawn (the sky).
    depths: Vec<f32>,
    /// The same at the `CENTRE_POINTS` centre points.
    centre: Vec<f32>,
}

impl DepthGrid {
    pub fn len(&self) -> usize {
        self.depths.len()
    }

    pub fn is_empty(&self) -> bool {
        self.depths.is_empty()
    }

    fn pixel(&self, i: usize) -> (u32, u32) {
        let side = self.side.max(1);
        let (x, y) = (i as u32 % side, i as u32 / side);
        ((2 * x + 1) * self.width / (2 * side), (2 * y + 1) * self.height / (2 * side))
    }

    /// Whether a world position lies within the picture (hidden or not).
    pub fn sees(&self, position: Vec3) -> bool {
        let clip = self.inv_view_proj.inverse() * position.extend(1.0);
        clip.w > 0.0 && clip.x.abs() <= clip.w && clip.y.abs() <= clip.w
    }

    /// World position of the surface at point `i`; None for the sky.
    pub fn point(&self, i: usize) -> Option<Vec3> {
        self.world(self.pixel(i), *self.depths.get(i)?)
    }

    fn centre_pixel(&self, k: usize) -> (u32, u32) {
        let step = self.height / 32;
        let at = |middle: u32, n: u32| (middle + n * step).saturating_sub(step);
        (at(self.width / 2, k as u32 % 3), at(self.height / 2, k as u32 / 3))
    }

    /// World position of the surface at centre point `k`; None for the sky.
    pub fn centre_point(&self, k: usize) -> Option<Vec3> {
        self.world(self.centre_pixel(k), *self.centre.get(k)?)
    }

    /// World ray through centre point `k`.
    pub fn centre_ray(&self, k: usize) -> Option<(Vec3, Vec3)> {
        self.ray_through(self.centre_pixel(k))
    }

    fn world(&self, (x, y): (u32, u32), depth: f32) -> Option<Vec3> {
        PickPixel {
            x,
            y,
            width: self.width,
            height: self.height,
            inv_view_proj: self.inv_view_proj,
            curvature: self.curvature,
        }
        .world(depth)
    }

    /// World ray through point `i`: origin on the near plane, unit direction.
    pub fn ray(&self, i: usize) -> Option<(Vec3, Vec3)> {
        self.ray_through(self.pixel(i))
    }

    fn ray_through(&self, (x, y): (u32, u32)) -> Option<(Vec3, Vec3)> {
        crate::pick::pixel_ray(self.inv_view_proj, (self.width, self.height), x as f32 + 0.5, y as f32 + 0.5)
    }
}

struct Slot {
    params: wgpu::Buffer,
    out: wgpu::Buffer,
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    /// The reading copied into this slot, its depths not yet in it.
    pending: Option<DepthGrid>,
    /// Copied this frame: to map once submitted.
    encoded: bool,
}

struct Made {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    slots: Vec<Slot>,
}

/// Made with the first reading asked: nothing while the bands do not ask.
#[derive(Default)]
pub(crate) struct GridReader {
    made: Option<Made>,
    answer: Option<DepthGrid>,
}

impl GridReader {
    fn make(device: &wgpu::Device) -> Made {
        let module = device.create_compute_module(wgpu::ShaderModuleDescriptor {
            label: Some("depth grid"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty,
            count: None,
        };
        let buffer_type = |ty| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("depth grid"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(1, buffer_type(wgpu::BufferBindingType::Uniform)),
                entry(2, buffer_type(wgpu::BufferBindingType::Storage { read_only: false })),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("depth grid"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: Some("depth grid"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let buffer = |label: &str, size: u64, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let slots = (0..SLOTS)
            .map(|_| Slot {
                params: buffer("depth grid", 16, wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST),
                out: buffer("depth grid out", BYTES, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC),
                buffer: buffer(
                    "depth grid readback",
                    crate::readback::readback_size(BYTES),
                    wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                ),
                state: Arc::new(AtomicU8::new(IDLE)),
                pending: None,
                encoded: false,
            })
            .collect();
        Made { pipeline, layout, slots }
    }

    /// Copy the grid of `side` points from `depth` (written this frame); not
    /// taken while every slot is still in flight.
    #[allow(clippy::too_many_arguments)] // the frame's own values
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        side: u32,
        size: (u32, u32),
        inv_view_proj: Mat4,
        curvature: Curvature,
        camera: Vec3,
    ) {
        let side = side.min(MAX_SIDE);
        if side == 0 || size.0 == 0 || size.1 == 0 {
            return;
        }
        let made = self.made.get_or_insert_with(|| Self::make(device));
        let Some(slot) = made.slots.iter_mut().find(|s| s.pending.is_none()) else {
            return;
        };
        queue.write_buffer(&slot.params, 0, bytemuck::cast_slice(&[side, size.0, size.1, 0u32]));
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("depth grid"),
            layout: &made.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: slot.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: slot.out.as_entire_binding(),
                },
            ],
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("depth grid"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&made.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&slot.out, 0, &slot.buffer, 0, BYTES);
        slot.pending = Some(DepthGrid {
            side,
            camera,
            width: size.0,
            height: size.1,
            inv_view_proj,
            curvature,
            depths: Vec::new(),
            centre: Vec::new(),
        });
        slot.encoded = true;
    }

    /// Map what was copied this frame, once its commands are submitted.
    pub fn after_submit(&mut self) {
        for slot in self.made.iter_mut().flat_map(|m| &mut m.slots) {
            if std::mem::take(&mut slot.encoded) {
                let state = slot.state.clone();
                slot.buffer.map_async(wgpu::MapMode::Read, .., move |r| {
                    state.store(if r.is_ok() { MAPPED } else { FAILED }, Ordering::Release);
                });
            }
        }
    }

    /// Read what the GPU has delivered (start of a frame).
    pub fn harvest(&mut self) {
        for slot in self.made.iter_mut().flat_map(|m| &mut m.slots) {
            let state = slot.state.load(Ordering::Acquire);
            if slot.pending.is_none() || (state != MAPPED && state != FAILED) {
                continue;
            }
            let pending = slot.pending.take();
            if state == MAPPED {
                if let Some(mut grid) = pending
                    && let Ok(view) = slot.buffer.get_mapped_range(..)
                {
                    let count = (grid.side * grid.side) as usize;
                    let depth = |b: &[u8; 4]| f32::from_le_bytes(*b);
                    let (words, _) = view.as_chunks::<4>();
                    grid.depths = words.iter().take(count).map(depth).collect();
                    grid.centre = words
                        .iter()
                        .skip((MAX_SIDE * MAX_SIDE) as usize)
                        .take(CENTRE_POINTS)
                        .map(depth)
                        .collect();
                    self.answer = Some(grid);
                }
                slot.buffer.unmap();
            }
            slot.state.store(IDLE, Ordering::Release);
        }
    }

    /// The reading delivered since the last call.
    pub fn take(&mut self) -> Option<DepthGrid> {
        self.answer.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_centre_points_do_not_depend_on_the_grid() {
        let grid = |side| DepthGrid {
            side,
            camera: Vec3::ZERO,
            width: 1280,
            height: 720,
            inv_view_proj: Mat4::IDENTITY,
            curvature: Curvature::FLAT,
            depths: Vec::new(),
            centre: Vec::new(),
        };
        for side in [3, 4, 5, 8, 12, 16] {
            let pixels: Vec<_> = (0..CENTRE_POINTS).map(|k| grid(side).centre_pixel(k)).collect();
            assert_eq!((pixels[0], pixels[4], pixels[8]), ((618, 338), (640, 360), (662, 382)));
        }
    }
}
