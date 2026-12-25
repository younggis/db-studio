//! Persistent `wgpu` vector layer renderer embedded in `egui` via `egui_wgpu::Callback`.
//!
//! Eliminates per-frame CPU projection and dynamic mesh rebuilding:
//! - Each layer uploads its flattened geometry **once** to GPU vertex/index/instance buffers
//!   using Relative-to-Center (RTC) `f32` offsets relative to `origin` (`[f64; 2]`) so high-zoom
//!   and large projected coordinates stay jitter-free.
//! - Pan and wheel-zoom only update a tiny 32-byte uniform buffer per layer.
//! - Polygon fills, thick line segments, and anti-aliased point circles each draw in 1 GPU call.

use std::collections::BTreeMap;
use std::sync::Arc;

use eframe::egui_wgpu::{self, CallbackTrait, ScreenDescriptor};
use eframe::wgpu;
use eframe::wgpu::util::DeviceExt;
use egui::{Color32, Rect};

/// CPU-side packed geometry for a single layer, built once and shared via `Arc`.
#[derive(Debug, Default)]
pub struct GpuLayerData {
    pub fingerprint: u64,
    /// Layer world-space origin (RTC anchor) in `f64` for jitter-free zoom.
    pub origin: [f64; 2],
    /// Pre-packed fill vertex bytes: `[dx: f32, dy: f32, r: f32, g: f32, b: f32, a: f32]`.
    pub fill_verts: Vec<u8>,
    /// Pre-packed fill triangle index bytes (`u32`).
    pub fill_indices: Vec<u8>,
    pub fill_index_count: u32,
    /// Pre-packed line instance bytes: `[x0, y0, x1, y1, r, g, b, a, width_px]`.
    pub line_instances: Vec<u8>,
    pub line_count: u32,
    /// Pre-packed point instance bytes: `[x, y, r, g, b, a, radius_px, stroke_w_px]`.
    pub point_instances: Vec<u8>,
    pub point_count: u32,
    /// Pre-packed heatmap instance bytes: `[x, y, radius_px]`.
    pub heat_instances: Vec<u8>,
    pub heat_count: u32,
}

impl GpuLayerData {
    pub fn is_empty(&self) -> bool {
        self.fill_index_count == 0
            && self.line_count == 0
            && self.point_count == 0
            && self.heat_count == 0
    }
}

#[inline]
pub fn push_f32(buf: &mut Vec<u8>, v: f32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
pub fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
pub fn color_to_rgba_f32(c: Color32) -> [f32; 4] {
    [
        c.r() as f32 / 255.0,
        c.g() as f32 / 255.0,
        c.b() as f32 / 255.0,
        c.a() as f32 / 255.0,
    ]
}

const VIEW_UNIFORM_SIZE: usize = 32; // 8 * f32

fn pack_view_uniform(delta_origin: [f32; 2], scale: f32, viewport_px: [f32; 2]) -> [u8; VIEW_UNIFORM_SIZE] {
    let mut out = [0u8; VIEW_UNIFORM_SIZE];
    out[0..4].copy_from_slice(&delta_origin[0].to_le_bytes());
    out[4..8].copy_from_slice(&delta_origin[1].to_le_bytes());
    out[8..12].copy_from_slice(&scale.to_le_bytes());
    out[12..16].copy_from_slice(&0.0_f32.to_le_bytes());
    out[16..20].copy_from_slice(&viewport_px[0].to_le_bytes());
    out[20..24].copy_from_slice(&viewport_px[1].to_le_bytes());
    out[24..28].copy_from_slice(&0.0_f32.to_le_bytes());
    out[28..32].copy_from_slice(&0.0_f32.to_le_bytes());
    out
}

const SHADER_FILL: &str = r#"
struct View {
    delta_origin: vec2<f32>,
    scale: f32,
    _pad0: f32,
    viewport: vec2<f32>,
    _pad1: vec2<f32>,
};
@group(0) @binding(0) var<uniform> view: View;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
};
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    let rel = (in.pos + view.delta_origin) * view.scale;
    let ndc = rel / (view.viewport * 0.5);
    var out: VsOut;
    out.clip = vec4<f32>(ndc.x, ndc.y, 0.0, 1.0);
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color.rgb * in.color.a, in.color.a);
}
"#;

const SHADER_LINE: &str = r#"
struct View {
    delta_origin: vec2<f32>,
    scale: f32,
    _pad0: f32,
    viewport: vec2<f32>,
    _pad1: vec2<f32>,
};
@group(0) @binding(0) var<uniform> view: View;

struct InstIn {
    @location(0) p0: vec2<f32>,
    @location(1) p1: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) width_px: f32,
};
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, inst: InstIn) -> VsOut {
    // 2 triangles (6 vertices) per segment instance
    var t: f32 = 0.0;
    var side: f32 = -1.0;
    switch (vid) {
        case 0u: { t = 0.0; side = -1.0; }
        case 1u: { t = 1.0; side = -1.0; }
        case 2u: { t = 1.0; side =  1.0; }
        case 3u: { t = 0.0; side = -1.0; }
        case 4u: { t = 1.0; side =  1.0; }
        default: { t = 0.0; side =  1.0; }
    }
    let a = (inst.p0 + view.delta_origin) * view.scale;
    let b = (inst.p1 + view.delta_origin) * view.scale;
    let dir = b - a;
    let len = max(length(dir), 1e-5);
    let nrm = vec2<f32>(-dir.y, dir.x) / len;
    let px = mix(a, b, t) + nrm * (side * inst.width_px * 0.5);
    let ndc = px / (view.viewport * 0.5);
    var out: VsOut;
    out.clip = vec4<f32>(ndc.x, ndc.y, 0.0, 1.0);
    out.color = inst.color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color.rgb * in.color.a, in.color.a);
}
"#;

const SHADER_POINT: &str = r#"
struct View {
    delta_origin: vec2<f32>,
    scale: f32,
    _pad0: f32,
    viewport: vec2<f32>,
    _pad1: vec2<f32>,
};
@group(0) @binding(0) var<uniform> view: View;

struct InstIn {
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) params: vec2<f32>, // x: radius_px, y: stroke_w_px
};
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) params: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, inst: InstIn) -> VsOut {
    var q: vec2<f32>;
    switch (vid) {
        case 0u: { q = vec2<f32>(-1.0, -1.0); }
        case 1u: { q = vec2<f32>( 1.0, -1.0); }
        case 2u: { q = vec2<f32>( 1.0,  1.0); }
        case 3u: { q = vec2<f32>(-1.0, -1.0); }
        case 4u: { q = vec2<f32>( 1.0,  1.0); }
        default: { q = vec2<f32>(-1.0,  1.0); }
    }
    let outer_r = inst.params.x + inst.params.y * 0.5 + 1.0;
    let center = (inst.pos + view.delta_origin) * view.scale;
    let px = center + q * outer_r;
    let ndc = px / (view.viewport * 0.5);
    var out: VsOut;
    out.clip = vec4<f32>(ndc.x, ndc.y, 0.0, 1.0);
    out.local = q * outer_r;
    out.color = inst.color;
    out.params = inst.params;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let dist = length(in.local);
    let r = in.params.x;
    let sw = in.params.y;
    let outer = r + sw * 0.5;
    let cov = 1.0 - smoothstep(outer - 0.75, outer + 0.75, dist);
    if (cov <= 0.001) {
        discard;
    }
    var col = in.color;
    if (sw > 0.01) {
        let ring = smoothstep(r - sw * 0.5 - 0.5, r - sw * 0.5 + 0.5, dist);
        col = mix(in.color, vec4<f32>(1.0, 1.0, 1.0, in.color.a), ring);
    }
    let a = col.a * cov;
    return vec4<f32>(col.rgb * a, a);
}
"#;

const SHADER_HEATMAP: &str = r#"
struct View {
    delta_origin: vec2<f32>,
    scale: f32,
    _pad0: f32,
    viewport: vec2<f32>,
    _pad1: vec2<f32>,
};
@group(0) @binding(0) var<uniform> view: View;

struct InstIn {
    @location(0) pos: vec2<f32>,
    @location(1) radius_px: f32,
};
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, inst: InstIn) -> VsOut {
    var q: vec2<f32>;
    switch (vid) {
        case 0u: { q = vec2<f32>(-1.0, -1.0); }
        case 1u: { q = vec2<f32>( 1.0, -1.0); }
        case 2u: { q = vec2<f32>( 1.0,  1.0); }
        case 3u: { q = vec2<f32>(-1.0, -1.0); }
        case 4u: { q = vec2<f32>( 1.0,  1.0); }
        default: { q = vec2<f32>(-1.0,  1.0); }
    }
    let center = (inst.pos + view.delta_origin) * view.scale;
    let px = center + q * inst.radius_px;
    let ndc = px / (view.viewport * 0.5);
    var out: VsOut;
    out.clip = vec4<f32>(ndc.x, ndc.y, 0.0, 1.0);
    out.uv = q;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let d2 = dot(in.uv, in.uv);
    if (d2 >= 1.0) {
        discard;
    }
    let falloff = exp(-3.5 * d2) * (1.0 - d2);
    // Warm amber -> orange -> crimson gradient matching existing heatmap look
    let col = mix(vec3<f32>(0.98, 0.80, 0.08), vec3<f32>(0.86, 0.15, 0.15), clamp(1.0 - d2 * 1.4, 0.0, 1.0));
    let a = falloff * 0.30;
    return vec4<f32>(col * a, a);
}
"#;

struct GpuLayerBuffers {
    fingerprint: u64,
    fill_vb: Option<wgpu::Buffer>,
    fill_ib: Option<wgpu::Buffer>,
    fill_index_count: u32,
    line_vb: Option<wgpu::Buffer>,
    line_count: u32,
    point_vb: Option<wgpu::Buffer>,
    point_count: u32,
    heat_vb: Option<wgpu::Buffer>,
    heat_count: u32,
    uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

pub struct GpuMapResources {
    bind_group_layout: wgpu::BindGroupLayout,
    fill_pipeline: wgpu::RenderPipeline,
    line_pipeline: wgpu::RenderPipeline,
    point_pipeline: wgpu::RenderPipeline,
    heatmap_pipeline: wgpu::RenderPipeline,
    layers: BTreeMap<(u64, usize), GpuLayerBuffers>,
}

impl GpuMapResources {
    fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gpu_map_view_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gpu_map_pipeline_layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let blend = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);

        let fill_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gpu_map_fill_shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_FILL.into()),
        });
        let fill_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gpu_map_fill_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &fill_shader,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 24,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 0, shader_location: 0 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 8, shader_location: 1 },
                    ],
                }],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &fill_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState { format: target_format, blend, write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState { count: crate::theme::UI_MSAA_SAMPLES, ..Default::default() },
            multiview: None,
            cache: None,
        });

        let line_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gpu_map_line_shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_LINE.into()),
        });
        let line_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gpu_map_line_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &line_shader,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 36,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &[
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 0, shader_location: 0 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 8, shader_location: 1 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 16, shader_location: 2 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 32, shader_location: 3 },
                    ],
                }],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &line_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState { format: target_format, blend, write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState { count: crate::theme::UI_MSAA_SAMPLES, ..Default::default() },
            multiview: None,
            cache: None,
        });

        let point_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gpu_map_point_shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_POINT.into()),
        });
        let point_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gpu_map_point_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &point_shader,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 32,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &[
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 0, shader_location: 0 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 8, shader_location: 1 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 24, shader_location: 2 },
                    ],
                }],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &point_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState { format: target_format, blend, write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState { count: crate::theme::UI_MSAA_SAMPLES, ..Default::default() },
            multiview: None,
            cache: None,
        });

        let heat_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gpu_map_heatmap_shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_HEATMAP.into()),
        });
        let heat_blend = Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        });
        let heatmap_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gpu_map_heatmap_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &heat_shader,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 12,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &[
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 0, shader_location: 0 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 8, shader_location: 1 },
                    ],
                }],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &heat_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState { format: target_format, blend: heat_blend, write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState { count: crate::theme::UI_MSAA_SAMPLES, ..Default::default() },
            multiview: None,
            cache: None,
        });

        Self {
            bind_group_layout,
            fill_pipeline,
            line_pipeline,
            point_pipeline,
            heatmap_pipeline,
            layers: BTreeMap::new(),
        }
    }
}

/// Initializes the shared `wgpu` pipelines using `eframe`'s actual swapchain
/// `target_format` (GL / DX12 / Vulkan / Metal).
pub fn init_gpu_map_resources(render_state: &egui_wgpu::RenderState) {
    let mut renderer = render_state.renderer.write();
    if !renderer.callback_resources.contains::<GpuMapResources>() {
        let res = GpuMapResources::new(&render_state.device, render_state.target_format);
        renderer.callback_resources.insert(res);
    }
}

pub struct GpuMapLayerEntry {
    pub slot: usize,
    pub data: Arc<GpuLayerData>,
}

pub struct GpuMapCallback {
    pub canvas_id: u64,
    pub center_x: f64,
    pub center_y: f64,
    pub scale: f64,
    pub viewport: [f32; 2],
    pub layers: Vec<GpuMapLayerEntry>,
}

impl CallbackTrait for GpuMapCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(resources) = callback_resources.get_mut::<GpuMapResources>() else {
            return Vec::new();
        };

        let active_slots: Vec<usize> = self.layers.iter().map(|e| e.slot).collect();
        resources.layers.retain(|k, _| k.0 != self.canvas_id || active_slots.contains(&k.1));

        for entry in &self.layers {
            let key = (self.canvas_id, entry.slot);
            let needs_upload = resources
                .layers
                .get(&key)
                .map(|b| b.fingerprint != entry.data.fingerprint)
                .unwrap_or(true);
            if needs_upload {
                let fill_vb = (!entry.data.fill_verts.is_empty()).then(|| {
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("gpu_map_fill_vb"),
                        contents: &entry.data.fill_verts,
                        usage: wgpu::BufferUsages::VERTEX,
                    })
                });
                let fill_ib = (!entry.data.fill_indices.is_empty()).then(|| {
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("gpu_map_fill_ib"),
                        contents: &entry.data.fill_indices,
                        usage: wgpu::BufferUsages::INDEX,
                    })
                });
                let line_vb = (!entry.data.line_instances.is_empty()).then(|| {
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("gpu_map_line_vb"),
                        contents: &entry.data.line_instances,
                        usage: wgpu::BufferUsages::VERTEX,
                    })
                });
                let point_vb = (!entry.data.point_instances.is_empty()).then(|| {
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("gpu_map_point_vb"),
                        contents: &entry.data.point_instances,
                        usage: wgpu::BufferUsages::VERTEX,
                    })
                });
                let heat_vb = (!entry.data.heat_instances.is_empty()).then(|| {
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("gpu_map_heat_vb"),
                        contents: &entry.data.heat_instances,
                        usage: wgpu::BufferUsages::VERTEX,
                    })
                });
                let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("gpu_map_view_ubo"),
                    size: VIEW_UNIFORM_SIZE as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("gpu_map_view_bg"),
                    layout: &resources.bind_group_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buf.as_entire_binding(),
                    }],
                });
                resources.layers.insert(
                    key,
                    GpuLayerBuffers {
                        fingerprint: entry.data.fingerprint,
                        fill_vb,
                        fill_ib,
                        fill_index_count: entry.data.fill_index_count,
                        line_vb,
                        line_count: entry.data.line_count,
                        point_vb,
                        point_count: entry.data.point_count,
                        heat_vb,
                        heat_count: entry.data.heat_count,
                        uniform_buf,
                        bind_group,
                    },
                );
            }

            if let Some(bufs) = resources.layers.get(&key) {
                let delta = [
                    (entry.data.origin[0] - self.center_x) as f32,
                    (entry.data.origin[1] - self.center_y) as f32,
                ];
                let bytes = pack_view_uniform(delta, self.scale as f32, self.viewport);
                queue.write_buffer(&bufs.uniform_buf, 0, &bytes);
            }
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(resources) = callback_resources.get::<GpuMapResources>() else {
            return;
        };
        for entry in &self.layers {
            let Some(bufs) = resources.layers.get(&(self.canvas_id, entry.slot)) else {
                continue;
            };
            if let (Some(vb), Some(ib)) = (&bufs.fill_vb, &bufs.fill_ib) {
                if bufs.fill_index_count > 0 {
                    render_pass.set_pipeline(&resources.fill_pipeline);
                    render_pass.set_bind_group(0, &bufs.bind_group, &[]);
                    render_pass.set_vertex_buffer(0, vb.slice(..));
                    render_pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    render_pass.draw_indexed(0..bufs.fill_index_count, 0, 0..1);
                }
            }
            if let Some(vb) = &bufs.line_vb {
                if bufs.line_count > 0 {
                    render_pass.set_pipeline(&resources.line_pipeline);
                    render_pass.set_bind_group(0, &bufs.bind_group, &[]);
                    render_pass.set_vertex_buffer(0, vb.slice(..));
                    render_pass.draw(0..6, 0..bufs.line_count);
                }
            }
            if let Some(vb) = &bufs.point_vb {
                if bufs.point_count > 0 {
                    render_pass.set_pipeline(&resources.point_pipeline);
                    render_pass.set_bind_group(0, &bufs.bind_group, &[]);
                    render_pass.set_vertex_buffer(0, vb.slice(..));
                    render_pass.draw(0..6, 0..bufs.point_count);
                }
            }
            if let Some(vb) = &bufs.heat_vb {
                if bufs.heat_count > 0 {
                    render_pass.set_pipeline(&resources.heatmap_pipeline);
                    render_pass.set_bind_group(0, &bufs.bind_group, &[]);
                    render_pass.set_vertex_buffer(0, vb.slice(..));
                    render_pass.draw(0..6, 0..bufs.heat_count);
                }
            }
        }
    }
}

pub fn make_gpu_map_shape(rect: Rect, callback: GpuMapCallback) -> egui::Shape {
    egui_wgpu::Callback::new_paint_callback(rect, callback).into()
}
