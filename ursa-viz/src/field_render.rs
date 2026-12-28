//! Drawing the field of dots with wgpu ([`crate::field`]).
//!
//! 1. **Count.** The edges are drawn as lines, additively, into a small
//!    texture of half floats, [`SUB`] texels to a dot's cell each way: in
//!    each texel, the sum of the colours of the edges through it and, in
//!    alpha, how many they are. A canvas of 1400 x 900 CSS pixels is 626 x
//!    404 texels, so an edge fills a tenth of the pixels it does as a line
//!    on a dense display.
//! 2. **Tone.** The texels of a cell become its dot: how full, by the
//!    logarithm of the edges through it, and in their mean colour.
//! 3. **Dots.** One quad over the canvas; a pixel reads its own cell.
//!
//! A half float holds whole numbers up to 2,048, so the edges are counted a
//! run at a time into a texture of its own, and the runs added up.
//!
//! The count a refinement makes ([`FieldRenderer::keep`]) stays: a moving
//! frame reads its dots from that, wherever the camera has gone, and counts
//! edges again only for what it does not cover.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::ops::Range;

use bytemuck::{Pod, Zeroable};

use crate::field::{Lattice, Tone, SUB};
use crate::scene::{rgba, Camera};

/// The texture the edges are counted in.
pub const COUNT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const TONE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Edges counted before a half float is added up elsewhere: one holds whole
/// numbers up to 2,048, and the middle of a graph of hubs has a tenth of its
/// edges through a texel.
const RUN: usize = 1 << 14;

/// The most edges a full dot's tone is spread over: past it, one edge alone
/// would not be seen.
const MOST_TONE: f32 = 300.0;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    /// The lattice's origin, and one over its size, in world units.
    world: [f32; 4],
    /// The canvas's top left in cells from the origin, a cell in pixels,
    /// and one over the canvas's height.
    dots: [f32; 4],
    /// This lattice in the kept one's cells: a cell's width, the origin's
    /// place, and what a kept count is multiplied by (0: there is none).
    kept: [f32; 4],
    /// What a count is multiplied by; the tone's two factors; and how
    /// strongly the dots are drawn.
    tone: [f32; 4],
    /// The lattice's size, in cells, and the pixels in a CSS pixel.
    size: [f32; 4],
    /// The camera, for the landmarks: its centre and its scale.
    camera: [f32; 4],
    pixel: [f32; 4],
    ink: [f32; 4],
    paper: [f32; 4],
}

const SHADER: &str = r#"
struct Uniforms {
    world: vec4<f32>,
    dots: vec4<f32>,
    kept: vec4<f32>,
    tone: vec4<f32>,
    size: vec4<f32>,
    camera: vec4<f32>,
    pixel: vec4<f32>,
    ink: vec4<f32>,
    paper: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var first: texture_2d<f32>;
@group(1) @binding(1) var second: texture_2d<f32>;

struct Counted {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) hidden: f32,
};

fn counted(x: f32, y: f32, color: vec4<f32>, hidden: f32) -> Counted {
    let at = (vec2<f32>(x, y) - u.world.xy) * u.world.zw;
    var out: Counted;
    // The first row of the texture is the lowest y.
    out.position = vec4<f32>(2.0 * at.x - 1.0, 1.0 - 2.0 * at.y, 0.0, 1.0);
    out.color = color.rgb;
    out.hidden = hidden;
    return out;
}

@vertex
fn count_vs(@location(0) x: f32, @location(1) y: f32, @location(2) color: vec4<f32>) -> Counted {
    return counted(x, y, color, 0.0);
}

@vertex
fn hiding_count_vs(
    @location(0) x: f32,
    @location(1) y: f32,
    @location(2) color: vec4<f32>,
    @location(3) flags: vec4<u32>,
) -> Counted {
    return counted(x, y, color, f32((flags.x & HIDDEN) != 0u));
}

@fragment
fn count_fs(in: Counted) -> @location(0) vec4<f32> {
    if (in.hidden > 0.0) {
        discard;
    }
    return vec4<f32>(in.color, 1.0);
}

@vertex
fn cover_vs(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4<f32> {
    // One triangle over the whole target.
    let c = vec2<f32>(f32((corner << 1u) & 2u), f32(corner & 2u));
    return vec4<f32>(2.0 * c - 1.0, 0.0, 1.0);
}

@fragment
fn add_fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(first, vec2<i32>(at.xy), 0);
}

// The mean of a cell's texels in the counts of this frame.
fn now(cell: vec2<i32>) -> vec4<f32> {
    var sum = vec4<f32>(0.0);
    for (var j = 0; j < SUB; j++) {
        for (var i = 0; i < SUB; i++) {
            sum += textureLoad(first, SUB * cell + vec2<i32>(i, j), 0);
        }
    }
    return sum / f32(SUB * SUB);
}

// The mean over the same square of the world in the kept counts, which may
// be of cells of another size.
fn before(cell: vec2<i32>) -> vec4<f32> {
    let n = 2 * SUB;
    var sum = vec4<f32>(0.0);
    for (var j = 0; j < n; j++) {
        for (var i = 0; i < n; i++) {
            let at = (vec2<f32>(cell) + (vec2<f32>(f32(i), f32(j)) + 0.5) / f32(n)) * u.kept.x + u.kept.yz;
            sum += textureLoad(second, vec2<i32>(floor(at * f32(SUB))), 0);
        }
    }
    return sum / f32(n * n);
}

@fragment
fn tone_fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let cell = vec2<i32>(at.xy);
    var c = vec4<f32>(0.0);
    var scale = 0.0;
    let lo = vec2<f32>(cell) * u.kept.x + u.kept.yz;
    let hi = lo + u.kept.x;
    if (u.kept.w > 0.0 && all(lo >= vec2<f32>(0.0)) && all(hi <= u.size.xy)) {
        c = before(cell);
        scale = u.kept.w;
    } else {
        c = now(cell);
        scale = u.tone.x;
    }
    if (c.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    // An edge through a cell is in SUB of its SUB * SUB texels.
    let edges = c.a * f32(SUB) * scale;
    let t = clamp(log(1.0 + edges * u.tone.y) * u.tone.z, 0.0, 1.0);
    return vec4<f32>(c.rgb / c.a, max(t, 1.0 / 255.0));
}

@fragment
fn dots_fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let px = u.dots.z;
    let q = vec2<f32>(u.dots.x + at.x / px, u.dots.y - at.y / px);
    let cell = floor(q);
    if (any(cell < vec2<f32>(0.0)) || any(cell >= u.size.xy)) {
        discard;
    }
    let c = textureLoad(first, vec2<i32>(cell), 0);
    if (c.a <= 0.0) {
        discard;
    }
    // To the cell's edge when full: neighbours touch, and a crowd is still
    // dots, on paper.
    let r = (0.09 + 0.41 * c.a * sqrt(c.a)) * px;
    let d = length(q - cell - 0.5) * px;
    let a = clamp(r + 0.5 - d, 0.0, 1.0) * min(1.0, 2.0 * r) * (0.4 + 0.6 * c.a) * u.tone.w;
    if (a <= 0.0) {
        discard;
    }
    return vec4<f32>(c.rgb * a, a);
}

struct Mark {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) radius: f32,
};

@vertex
fn landmark_vs(@builtin(vertex_index) corner: u32, @location(0) at: vec3<f32>) -> Mark {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let local = corners[corner] * (at.z + 1.5 * u.size.z + 1.0);
    var out: Mark;
    out.position = vec4<f32>((at.xy - u.camera.xy) * u.camera.zw + local * u.pixel.xy, 0.0, 1.0);
    out.local = local;
    out.radius = at.z;
    return out;
}

@fragment
fn landmark_fs(in: Mark) -> @location(0) vec4<f32> {
    let d = length(in.local);
    let outer = clamp(in.radius + 1.5 * u.size.z + 0.5 - d, 0.0, 1.0);
    if (outer <= 0.0) {
        discard;
    }
    let inner = clamp(in.radius + 0.5 - d, 0.0, 1.0);
    let a = outer * u.pixel.z;
    return vec4<f32>(mix(u.paper.rgb, u.ink.rgb, inner) * a, a);
}
"#;

fn shader_source() -> String {
    format!(
        "const HIDDEN: u32 = {}u;\nconst SUB: i32 = {SUB};\n{SHADER}",
        crate::highlight::flag::HIDDEN
    )
}

/// The buffers of the graph the edges are counted from
/// ([`crate::render::Renderer`]'s own).
pub struct Edges<'a> {
    pub x: &'a wgpu::Buffer,
    pub y: &'a wgpu::Buffer,
    pub color: &'a wgpu::Buffer,
    /// The flags, while a node is hidden.
    pub flags: Option<&'a wgpu::Buffer>,
    pub lines: &'a wgpu::Buffer,
}

/// One frame's field: the camera, how it is toned, and how strongly.
#[derive(Debug, Clone, Copy)]
pub struct Look {
    pub camera: Camera,
    pub tone: Tone,
    /// How strongly the rest is drawn under a highlight: 1 without.
    pub rest: f32,
    /// Canvas pixels in a CSS pixel.
    pub ratio: f32,
    /// The landmarks' ink and the paper round them.
    pub ink: u32,
    pub paper: [f32; 4],
}

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Drop for Target {
    fn drop(&mut self) {
        self.texture.destroy();
    }
}

/// The textures, for a canvas of one size.
struct Targets {
    size: (u32, u32),
    run: Target,
    now: Target,
    kept: Target,
    tones: Target,
    /// `run` to be added up, the counts to be toned, the tones to be drawn.
    add: wgpu::BindGroup,
    tone_now: wgpu::BindGroup,
    tone_kept: wgpu::BindGroup,
    draw: wgpu::BindGroup,
}

/// What the kept count is of.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Kept {
    camera: Camera,
    ratio: f32,
    edges: usize,
}

/// The GPU side of the field.
pub struct FieldRenderer {
    count: wgpu::RenderPipeline,
    hiding_count: wgpu::RenderPipeline,
    add: wgpu::RenderPipeline,
    tone: wgpu::RenderPipeline,
    dots: wgpu::RenderPipeline,
    landmark: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    textures: wgpu::BindGroupLayout,
    targets: RefCell<Option<Targets>>,
    kept: Cell<Option<Kept>>,
    landmarks: wgpu::Buffer,
    n_landmarks: u32,
    /// Edges counted so far, over every frame: for tests and the bench.
    counted: Cell<u64>,
}

/// Where a draw's counts go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Into {
    Now,
    Kept,
}

/// The most landmarks the buffer holds.
const LANDMARK_ROOM: usize = 256;

impl FieldRenderer {
    /// Whether `adapter` can add up half floats, which the field needs:
    /// WebGPU always can, and WebGL2 with `EXT_color_buffer_float` or its
    /// half-float sibling, which nearly every device has.
    pub fn supported(adapter: &wgpu::Adapter) -> bool {
        let format = adapter.get_texture_format_features(COUNT_FORMAT);
        let usages = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        format.allowed_usages.contains(usages)
            && (format.flags).contains(wgpu::TextureFormatFeatureFlags::BLENDABLE)
    }

    /// For frames in `format`.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ursa-viz field"),
            source: wgpu::ShaderSource::Wgsl(Cow::Owned(shader_source())),
        });
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let uniforms = buffer(
            "field uniforms",
            std::mem::size_of::<Uniforms>() as u64,
            wgpu::BufferUsages::UNIFORM,
        );
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("field uniforms"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("field uniforms"),
            layout: &uniform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            }],
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let textures = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("field textures"),
            entries: &[texture(0), texture(1)],
        });
        let plain = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("field"),
            bind_group_layouts: &[Some(&uniform_layout)],
            immediate_size: 0,
        });
        let reading = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("field, reading"),
            bind_group_layouts: &[Some(&uniform_layout), Some(&textures)],
            immediate_size: 0,
        });
        let one = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let sum = Some(wgpu::BlendState {
            color: one,
            alpha: one,
        });
        let over = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let pipeline = |label: &str,
                        layout: &wgpu::PipelineLayout,
                        (vs, fs): (&str, &str),
                        topology: wgpu::PrimitiveTopology,
                        buffers: &[wgpu::VertexBufferLayout],
                        format: wgpu::TextureFormat,
                        blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let attribute = |format, shader_location| {
            [wgpu::VertexAttribute {
                format,
                offset: 0,
                shader_location,
            }]
        };
        let attributes = [
            attribute(wgpu::VertexFormat::Float32, 0),
            attribute(wgpu::VertexFormat::Float32, 1),
            attribute(wgpu::VertexFormat::Unorm8x4, 2),
            attribute(wgpu::VertexFormat::Uint8x4, 3),
        ];
        let per_node = attributes
            .each_ref()
            .map(|attributes| wgpu::VertexBufferLayout {
                array_stride: 4,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes,
            });
        let (lines, triangles) = (
            wgpu::PrimitiveTopology::LineList,
            wgpu::PrimitiveTopology::TriangleList,
        );
        let landmark_attributes = attribute(wgpu::VertexFormat::Float32x3, 0);
        Self {
            count: pipeline(
                "field, counting",
                &plain,
                ("count_vs", "count_fs"),
                lines,
                &per_node[..3],
                COUNT_FORMAT,
                sum,
            ),
            hiding_count: pipeline(
                "field, counting, some hidden",
                &plain,
                ("hiding_count_vs", "count_fs"),
                lines,
                &per_node,
                COUNT_FORMAT,
                sum,
            ),
            add: pipeline(
                "field, adding up",
                &reading,
                ("cover_vs", "add_fs"),
                triangles,
                &[],
                COUNT_FORMAT,
                sum,
            ),
            tone: pipeline(
                "field, tones",
                &reading,
                ("cover_vs", "tone_fs"),
                triangles,
                &[],
                TONE_FORMAT,
                None,
            ),
            dots: pipeline(
                "field, dots",
                &reading,
                ("cover_vs", "dots_fs"),
                triangles,
                &[],
                format,
                over,
            ),
            landmark: pipeline(
                "field, landmarks",
                &plain,
                ("landmark_vs", "landmark_fs"),
                triangles,
                &[wgpu::VertexBufferLayout {
                    array_stride: 12,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &landmark_attributes,
                }],
                format,
                over,
            ),
            uniforms,
            bind_group,
            textures,
            targets: RefCell::new(None),
            kept: Cell::new(None),
            landmarks: buffer(
                "field landmarks",
                12 * LANDMARK_ROOM as u64,
                wgpu::BufferUsages::VERTEX,
            ),
            n_landmarks: 0,
            counted: Cell::new(0),
        }
    }

    /// Draw these nodes over the field, largest first: each its place and
    /// its radius in pixels.
    pub fn set_landmarks(&mut self, queue: &wgpu::Queue, nodes: &[[f32; 3]]) {
        let nodes = &nodes[..nodes.len().min(LANDMARK_ROOM)];
        self.n_landmarks = nodes.len() as u32;
        if !nodes.is_empty() {
            queue.write_buffer(&self.landmarks, 0, bytemuck::cast_slice(nodes));
        }
    }

    pub fn landmarks(&self) -> u32 {
        self.n_landmarks
    }

    /// Edges counted so far.
    pub fn counted(&self) -> u64 {
        self.counted.get()
    }

    /// Whether the kept count is of `camera`, and has all that `other` sees.
    pub fn covers(&self, camera: &Camera, other: &Camera) -> bool {
        (self.kept.get())
            .filter(|k| k.camera == *camera)
            .is_some_and(|k| Lattice::of(&k.camera, k.ratio).covers(other))
    }

    fn make_targets(&self, device: &wgpu::Device, size: (u32, u32)) {
        let mut targets = self.targets.borrow_mut();
        if targets.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        *targets = None;
        self.kept.set(None);
        let target = |label, scale: u32, format| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: scale * size.0,
                    height: scale * size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            Target { texture, view }
        };
        let run = target("field, a run", SUB, COUNT_FORMAT);
        let now = target("field, now", SUB, COUNT_FORMAT);
        let kept = target("field, kept", SUB, COUNT_FORMAT);
        let tones = target("field, tones", 1, TONE_FORMAT);
        let group = |first: &Target, second: &Target| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("field textures"),
                layout: &self.textures,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&first.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&second.view),
                    },
                ],
            })
        };
        *targets = Some(Targets {
            size,
            add: group(&run, &run),
            tone_now: group(&now, &kept),
            tone_kept: group(&kept, &kept),
            draw: group(&tones, &tones),
            run,
            now,
            kept,
            tones,
        });
    }

    fn write_uniforms(&self, queue: &wgpu::Queue, look: &Look, scale: f32, kept: [f32; 4]) {
        let l = Lattice::of(&look.camera, look.ratio);
        let c = &look.camera;
        let (w, h) = (f64::from(c.viewport.0), f64::from(c.viewport.1));
        let zoom = f64::from(c.pixels_per_unit).max(1e-30);
        let left = f64::from(c.center.0) - 0.5 * w / zoom;
        let top = f64::from(c.center.1) + 0.5 * h / zoom;
        let most = look.tone.full.min(MOST_TONE);
        let u = Uniforms {
            world: [
                l.origin.0 as f32,
                l.origin.1 as f32,
                (1.0 / (l.cell * f64::from(l.cols))) as f32,
                (1.0 / (l.cell * f64::from(l.rows))) as f32,
            ],
            dots: [
                ((left - l.origin.0) / l.cell) as f32,
                ((top - l.origin.1) / l.cell) as f32,
                (l.cell * zoom) as f32,
                0.0,
            ],
            kept,
            tone: [
                scale,
                most / look.tone.full,
                1.0 / (1.0 + most).ln(),
                look.tone.dots * look.rest,
            ],
            size: [l.cols as f32, l.rows as f32, look.ratio, 0.0],
            camera: [
                c.center.0,
                c.center.1,
                2.0 * c.pixels_per_unit / c.viewport.0,
                2.0 * c.pixels_per_unit / c.viewport.1,
            ],
            pixel: [
                2.0 / c.viewport.0,
                2.0 / c.viewport.1,
                look.tone.dots * look.rest,
                0.0,
            ],
            ink: rgba(look.ink),
            paper: look.paper,
        };
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&u));
    }

    /// Count a run of the edges into a target, over what it holds or
    /// (`clear`) from nothing.
    fn count_edges(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &Targets,
        into: Into,
        clear: bool,
        edges: &Edges<'_>,
        range: Range<usize>,
    ) {
        let target = match into {
            Into::Now => &targets.now,
            Into::Kept => &targets.kept,
        };
        self.counted.set(self.counted.get() + range.len() as u64);
        let draw = |encoder: &mut wgpu::CommandEncoder, view, range: Range<usize>| {
            let mut pass = begin(encoder, view, true);
            pass.set_bind_group(0, &self.bind_group, &[]);
            match edges.flags {
                Some(flags) => {
                    pass.set_pipeline(&self.hiding_count);
                    pass.set_vertex_buffer(3, flags.slice(..));
                }
                None => pass.set_pipeline(&self.count),
            }
            pass.set_vertex_buffer(0, edges.x.slice(..));
            pass.set_vertex_buffer(1, edges.y.slice(..));
            pass.set_vertex_buffer(2, edges.color.slice(..));
            pass.set_index_buffer(edges.lines.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(2 * range.start as u32..2 * range.end as u32, 0, 0..1);
        };
        if clear && range.len() <= RUN {
            return draw(encoder, &target.view, range);
        }
        if clear {
            drop(begin(encoder, &target.view, true));
        }
        let mut at = range.start;
        while at < range.end {
            let end = range.end.min(at + RUN);
            draw(encoder, &targets.run.view, at..end);
            let mut pass = begin(encoder, &target.view, false);
            pass.set_pipeline(&self.add);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_bind_group(1, &targets.add, &[]);
            pass.draw(0..3, 0..1);
            at = end;
        }
    }

    fn make_tones(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &Targets,
        from: &wgpu::BindGroup,
    ) {
        let mut pass = begin(encoder, &targets.tones.view, true);
        pass.set_pipeline(&self.tone);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_bind_group(1, from, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Make the dots of a frame, to be drawn by [`FieldRenderer::pass`] in
    /// the same submission: from the kept count, if it is of the camera
    /// `kept`, where it reaches, and elsewhere from the first `prefix` of
    /// the `all` edges, which are not read if it reaches everywhere.
    #[allow(clippy::too_many_arguments)]
    pub fn frame(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        look: &Look,
        edges: &Edges<'_>,
        prefix: usize,
        all: usize,
        kept: Option<&Camera>,
    ) {
        self.make_targets(device, Lattice::size(look.camera.viewport, look.ratio));
        let targets = self.targets.borrow();
        let Some(targets) = targets.as_ref() else {
            return;
        };
        let held = self
            .kept
            .get()
            .filter(|k| Some(&k.camera) == kept && k.edges > 0 && k.ratio == look.ratio);
        let place = held.map_or([0.0; 4], |k| {
            let from = Lattice::of(&k.camera, k.ratio);
            let to = Lattice::of(&look.camera, look.ratio);
            let wide = to.cell / from.cell;
            [
                wide as f32,
                ((to.origin.0 - from.origin.0) / from.cell) as f32,
                ((to.origin.1 - from.origin.1) / from.cell) as f32,
                (wide * all as f64 / k.edges as f64) as f32,
            ]
        });
        self.write_uniforms(queue, look, all as f32 / prefix.max(1) as f32, place);
        let covered = held.is_some_and(|k| Lattice::of(&k.camera, k.ratio).covers(&look.camera));
        if covered {
            drop(begin(encoder, &targets.now.view, true));
        } else {
            self.count_edges(encoder, targets, Into::Now, true, edges, 0..prefix);
        }
        self.make_tones(encoder, targets, &targets.tone_now);
    }

    /// Count this run of the edges into the count that is kept, from
    /// nothing if `clear`; with `last`, make its dots, to be drawn by
    /// [`FieldRenderer::pass`] in the same submission.
    #[allow(clippy::too_many_arguments)]
    pub fn keep(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        look: &Look,
        edges: &Edges<'_>,
        range: Range<usize>,
        clear: bool,
        last: bool,
    ) {
        self.make_targets(device, Lattice::size(look.camera.viewport, look.ratio));
        let targets = self.targets.borrow();
        let Some(targets) = targets.as_ref() else {
            return;
        };
        self.write_uniforms(queue, look, 1.0, [0.0; 4]);
        self.count_edges(encoder, targets, Into::Kept, clear, edges, range.clone());
        self.kept.set(Some(Kept {
            camera: look.camera,
            ratio: look.ratio,
            edges: range.end,
        }));
        if last {
            self.make_tones(encoder, targets, &targets.tone_kept);
        }
    }

    /// The dots, into a frame.
    pub fn pass(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(targets) = self.targets.borrow().as_ref() {
            pass.set_pipeline(&self.dots);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_bind_group(1, &targets.draw, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// The landmarks, into a frame. Alone (over a frame whose dots were
    /// drawn before), it needs [`FieldRenderer::place`] first.
    pub fn pass_landmarks(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.n_landmarks > 0 {
            pass.set_pipeline(&self.landmark);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.landmarks.slice(..12 * u64::from(self.n_landmarks)));
            pass.draw(0..6, 0..self.n_landmarks);
        }
    }

    /// Say where the camera is, for a frame that makes no dots.
    pub fn place(&self, queue: &wgpu::Queue, look: &Look) {
        self.write_uniforms(queue, look, 1.0, [0.0; 4]);
    }

    /// The bytes its textures hold.
    pub fn texture_bytes(&self) -> u64 {
        self.targets.borrow().as_ref().map_or(0, |t| {
            let cells = u64::from(t.size.0) * u64::from(t.size.1);
            cells * (3 * 8 * u64::from(SUB * SUB) + 4)
        })
    }
}

/// A pass over all of `view`, from nothing or over what it holds.
fn begin<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    clear: bool,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("field"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: match clear {
                    true => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    false => wgpu::LoadOp::Load,
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shader_is_valid_wgsl_and_has_its_entry_points() {
        let module = naga::front::wgsl::parse_str(&shader_source()).expect("the shader parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("the shader is valid");
        let names: Vec<&str> = (module.entry_points.iter())
            .map(|e| e.name.as_str())
            .collect();
        for name in [
            "count_vs",
            "hiding_count_vs",
            "count_fs",
            "cover_vs",
            "add_fs",
            "tone_fs",
            "dots_fs",
            "landmark_vs",
            "landmark_fs",
        ] {
            assert!(names.contains(&name), "{name} is missing");
        }
    }

    #[test]
    fn the_uniforms_are_nine_vectors() {
        assert_eq!(std::mem::size_of::<Uniforms>(), 9 * 16);
    }
}
