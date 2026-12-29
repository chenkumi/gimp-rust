//! NSH GPU view renderer, running on NSH's render thread.
//!
//! The engine session is shared with the UI thread (process-global, see `crate::session`). This thread owns a
//! `TileWorker` that pulls display tiles from the engine in the background, uploads changed tiles as wgpu
//! textures and draws the visible ones with a textured-quad pipeline. The UI thread only sends the viewport and
//! a model serial as props.
//!
//! 透明棋盤格對應 GIMP(GPL-3.0-or-later):`libgimpbase/gimpchecks.c`(`gimp_checks_get_colors`,預設 `transparency-type`
//! = Mid-tone checks:0.6 / 0.4,R'G'B')與 `app/display/gimpdisplayshell-draw.c`(`transparency-size` 預設 Medium =
//! `1 << (size + 2)` = 8 螢幕像素,圖樣固定在畫面上)。類型與大小由 View > Transparency 選(`checks_of`);未對齊:
//! 自訂色(`transparency-custom-color1/2`)在 Edit > Settings 填十六進位色碼、沒有色盤;預設在兩種主題都是同一組顏色(GIMP 的預設不隨主題變)。

use app_core::tool::ViewTurn;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use app_core::ants::{AntVertex, push_dashes};
use app_core::tool::guides::GRID_MIN_PX;
use app_core::{TILE, TileWorker, Viewport};
use gimp_engine::render::DisplayTileKey;
use nsh_core::JsonValue;
use nsh_gpu::{GpuContext, GpuFrame, GpuRenderer, wgpu};

const WGSL: &str = r#"
// `turn`: the view's rotation and mirroring (row-major 2×2); `centre`: of the unturned view (xy) and of the screen (zw).
struct U { rect: vec4<f32>, view: vec2<f32>, pad: vec2<f32>, ca: vec4<f32>, cb: vec4<f32>, turn: vec4<f32>, centre: vec4<f32>, preview: vec4<f32> };
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
struct VOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VOut {
    var c = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0));
    let uv = c[i];
    let q = u.rect.xy + uv * u.rect.zw - u.centre.xy;
    let p = vec2<f32>(dot(u.turn.xy, q), dot(u.turn.zw, q)) + u.centre.zw;
    var o: VOut;
    o.pos = vec4<f32>(p.x / u.view.x * 2.0 - 1.0, 1.0 - p.y / u.view.y * 2.0, 0.0, 1.0);
    o.uv = uv;
    return o;
}

// View > Display Filters, ported from GIMP (GPL-3.0-or-later) `modules/display-filter-color-blind.c`
// (`cdisplay_colorblind_convert_buffer` / `_changed`, Brettel-Vienot-Mollon), `-gamma.c`, `-high-contrast.c` and
// `-aces-rrt.c` (the display texture is 8-bit, so it only sees values up to 1).
// `u.pad.y`: the stack, three bits per filter from the low end (1 protanopia, 2 deuteranopia, 3 tritanopia, 4 gamma,
// 5 contrast, 6 ACES RRT); `u.cb.w`: gamma; `u.preview.y`: contrast cycles; `u.preview.z`: ACES exposure.
fn to_linear(v: vec3<f32>) -> vec3<f32> {
    return select(pow((v + 0.055) / 1.055, vec3<f32>(2.4)), v / 12.92, v <= vec3<f32>(0.04045));
}
fn to_gamma(v: vec3<f32>) -> vec3<f32> {
    let c = max(v, vec3<f32>(0.0));
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}
fn colorblind(rgb: vec3<f32>, kind: i32) -> vec3<f32> {
    let r0 = vec3<f32>(0.05059983, 0.08585369, 0.00952420);
    let r1 = vec3<f32>(0.01893033, 0.08925308, 0.01370054);
    let r2 = vec3<f32>(0.00292202, 0.00975732, 0.07145979);
    let e = vec3<f32>(r0.x + r0.y + r0.z, r1.x + r1.y + r1.z, r2.x + r2.y + r2.z);
    let lin = to_linear(rgb);
    var l = dot(lin, r0);
    var m = dot(lin, r1);
    var s = dot(lin, r2);
    if (kind == 3) {
        // Anchors 575 nm and 475 nm replaced by 660 nm / 485 nm for tritans.
        let p = vec3<f32>(0.0914, 0.007009, 0.0);
        let q = vec3<f32>(0.1284, 0.2237, 0.3636);
        let n = select(cross(e, q), cross(e, p), m / max(l, 1e-6) < e.y / e.x);
        s = -(n.x * l + n.y * m) / n.z;
    } else {
        let p = vec3<f32>(0.9856, 0.7325, 0.001079);
        let q = vec3<f32>(0.08008, 0.1579, 0.5897);
        if (kind == 2) {
            let n = select(cross(e, q), cross(e, p), s / max(l, 1e-6) < e.z / e.x);
            m = -(n.x * l + n.z * s) / n.y;
        } else {
            let n = select(cross(e, q), cross(e, p), s / max(m, 1e-6) < e.z / e.y);
            l = -(n.y * m + n.z * s) / n.x;
        }
    }
    let lms = vec3<f32>(l, m, s);
    return to_gamma(vec3<f32>(
        dot(lms, vec3<f32>(30.830854, -29.832659, 1.610474)),
        dot(lms, vec3<f32>(-6.481468, 17.715578, -2.532642)),
        dot(lms, vec3<f32>(-0.375690, -1.199062, 14.273846))));
}
fn display_filter(rgb: vec3<f32>) -> vec3<f32> {
    var code = i32(u.pad.y);
    var out = rgb;
    for (var n = 0; n < 6; n++) {
        let kind = code & 7;
        code = code >> 3u;
        if (kind >= 1 && kind <= 3) { out = colorblind(out, kind); }
        if (kind == 4) { out = pow(max(out, vec3<f32>(0.0)), vec3<f32>(1.0 / u.cb.w)); }
        if (kind == 5) { out = 0.5 * (1.0 + sin(u.preview.y * 6.2831853 * out)); }
        if (kind == 6) {
            let x = to_linear(out) * pow(2.0, u.preview.z);
            out = to_gamma((x * (x + 0.0245786) - 0.000090537) / (x * (0.983729 * x + 0.4329510) + 0.238081));
        }
    }
    return out;
}

@fragment
fn fs(i: VOut) -> @location(0) vec4<f32> {
    // Tiles are premultiplied; what is transparent shows the checkerboard (`u.ca` / `u.cb`: the two colours, the size in
    // screen pixels in `ca.w`; from `transparency-type` / `transparency-size`), fixed to the view.
    let c = textureSample(tex, samp, i.uv) * u.preview.x;
    let cell = floor(i.pos.xy / (u.ca.w * u.pad.x));
    let dark = (i32(cell.x) + i32(cell.y)) & 1;
    let g = select(u.ca.rgb, u.cb.rgb, dark == 1);
    return vec4<f32>(display_filter(c.rgb + (1.0 - c.a) * g), 1.0);
}
"#;

/// Marching ants and rubber bands: thin quads, already in clip space, shaded black or white.
const LINE_WGSL: &str = r#"
struct VOut { @builtin(position) pos: vec4<f32>, @location(0) @interpolate(flat) shade: f32 };
@vertex
fn vs(@location(0) p: vec2<f32>, @location(1) s: f32) -> VOut {
    var o: VOut;
    o.pos = vec4<f32>(p, 0.0, 1.0);
    o.shade = s;
    return o;
}
@fragment
fn fs(i: VOut) -> @location(0) vec4<f32> {
    // 2 and 3: the grid's black and white, half transparent; -(1 + 0xRRGGBB): a grid colour of the image.
    if (i.shade < -0.5) {
        let c = u32(-i.shade) - 1u;
        return vec4<f32>(f32((c >> 16u) & 255u) / 255.0, f32((c >> 8u) & 255u) / 255.0, f32(c & 255u) / 255.0, 0.5);
    }
    // 4: the selected text's highlight, translucent blue (the characters stay readable).
    // 5: the layer boundary's yellow, 6: the canvas boundary's orange (`gimpcanvas-style.c`).
    // 7: 變形網格的半透明灰。
    if (i.shade > 6.5) { return vec4<f32>(0.5, 0.5, 0.5, 0.6); }
    if (i.shade > 5.5) { return vec4<f32>(1.0, 0.5, 0.0, 1.0); }
    if (i.shade > 4.5) { return vec4<f32>(1.0, 1.0, 0.0, 1.0); }
    if (i.shade > 3.5) { return vec4<f32>(0.15, 0.45, 1.0, 0.35); }
    if (i.shade > 2.5) { return vec4<f32>(1.0, 1.0, 1.0, 0.5); }
    if (i.shade > 1.5) { return vec4<f32>(0.0, 0.0, 0.0, 0.5); }
    return vec4<f32>(i.shade, i.shade, i.shade, 1.0);
}
// The darkened area outside a crop frame: black, `shade` is its opacity.
@fragment
fn fs_dim(i: VOut) -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, i.shade);
}
"#;

/// Marching speed, physical pixels per second.
fn ants_speed() -> f32 {
    let step = app_core::prefs::get("ants-step").and_then(|v| v.parse::<f64>().ok()).unwrap_or(ANTS_STEP_MS);
    (1000.0 / step.clamp(10.0, 10_000.0)) as f32
}

/// 螞蟻線每走一像素的毫秒數(GIMP 的 `marching-ants-speed`;GIMP 預設 200,本程式沿用原本較快的 70)。
pub const ANTS_STEP_MS: f64 = 70.0;
/// Upper bound on dash vertices per frame, so a pathological outline cannot stall the frame.
const MAX_LINE_VERTICES: usize = 600_000;
/// Tool outlines (a deformation lattice can be very long) stop earlier, so the handles drawn after them always fit.
const CONTENT_LINE_VERTICES: usize = MAX_LINE_VERTICES - 30_000;
struct Gpu {
    format: wgpu::TextureFormat,
    line_pipeline: wgpu::RenderPipeline,
    dim_pipeline: wgpu::RenderPipeline,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    linear: wgpu::Sampler,
    nearest: wgpu::Sampler,
}

struct Tile {
    w: u32,
    h: u32,
    texture: wgpu::Texture,
    uniform: wgpu::Buffer,
    bind_linear: wgpu::BindGroup,
    bind_nearest: wgpu::BindGroup,
    last_used: u64,
}

/// The inside of a pixel outline (even-odd) as rectangles `[x0, y0, x1, y1]`: between two heights where an edge starts
/// or ends, the upright edges crossing that band pair up.
fn outline_spans(loops: &[Vec<gimp_engine::Point>]) -> Vec<[i32; 4]> {
    let mut edges: Vec<(i32, i32, i32)> = loops
        .iter()
        .flat_map(|l| l.iter().zip(l.iter().cycle().skip(1)))
        .filter(|(a, b)| a.x == b.x && a.y != b.y)
        .map(|(a, b)| (a.y.min(b.y), a.y.max(b.y), a.x))
        .collect();
    edges.sort_unstable();
    let mut heights: Vec<i32> = edges.iter().flat_map(|e| [e.0, e.1]).collect();
    heights.sort_unstable();
    heights.dedup();
    let (mut spans, mut active, mut next) = (Vec::new(), Vec::<(i32, i32)>::new(), 0);
    for band in heights.windows(2) {
        active.retain(|&(_, end)| end > band[0]);
        while next < edges.len() && edges[next].0 <= band[0] {
            active.push((edges[next].2, edges[next].1));
            next += 1;
        }
        active.sort_unstable();
        spans.extend(active.chunks_exact(2).map(|p| [p[0].0, band[0], p[1].0, band[1]]));
    }
    spans
}

/// 畫不到的地方加暗的不透明度。
const MUTE_OPACITY: f32 = 0.35;
/// 加暗的矩形上限;再碎的選取(雜訊圖的魔術棒)不加暗,免得卡住畫面。
const MAX_MUTED_RECTS: usize = 50_000;

/// `canvas` 扣掉 `selected` 剩下的矩形。`selected` 照 `outline_spans` 的順序:一段高度一組,由上而下,組內由左而右。
fn unpaintable(canvas: [i32; 4], selected: &[[i32; 4]]) -> Vec<[i32; 4]> {
    let [cx0, cy0, cx1, cy1] = canvas;
    let (mut out, mut top) = (Vec::new(), cy0);
    for band in selected.chunk_by(|a, b| a[1] == b[1]) {
        let (y0, y1) = (band[0][1].max(cy0), band[0][3].min(cy1));
        if y1 <= y0 {
            continue;
        }
        if y0 > top {
            out.push([cx0, top, cx1, y0]);
        }
        let mut left = cx0;
        for s in band {
            let (x0, x1) = (s[0].max(cx0), s[2].min(cx1));
            if x1 > x0 {
                if x0 > left {
                    out.push([left, y0, x0, y1]);
                }
                left = x1;
            }
        }
        if cx1 > left {
            out.push([left, y0, cx1, y1]);
        }
        top = y1;
    }
    if cy1 > top {
        out.push([cx0, top, cx1, cy1]);
    }
    out
}

/// 加暗的矩形與算出它們時的輸入。外框在背景計算,新的算好前會先拿到舊的或空的,所以依據是外框本身而不是版本號。
#[derive(Default)]
struct Muted {
    of: Option<(Option<[i32; 4]>, (u32, u32), Option<std::sync::Arc<gimp_engine::SelectionOutline>>)>,
    rects: Vec<[i32; 4]>,
}

#[derive(Default)]
pub struct CanvasRenderer {
    /// View > Shade Unpaintable Area,且目前是繪圖或填色工具。
    mute: bool,
    muted: Muted,
    worker: Option<TileWorker>,
    /// The workspace epoch the worker and the tile textures belong to.
    epoch: u64,
    gpu: Option<Gpu>,
    tiles: HashMap<DisplayTileKey, Tile>,
    visible: Vec<DisplayTileKey>,
    uploaded_opacity: Option<(u64, gimp_engine::LayerId, f32)>,
    level: u8,
    /// Image coordinates of tile (0, 0), see `app_core::Frame::origin`.
    origin: (i32, i32),
    frame_no: u64,

    /// Viewport from the UI thread: zoom and pan in points. `None` = fit the window.
    ui_vp: Option<[f32; 3]>,
    /// Rubber band of a selection drag: `[kind (0 rect, 1 ellipse, 2 rounded rect), x0, y0, x1, y1, radius]` in image
    /// coordinates.
    brush_cursor: Option<[f32; 3]>,
    rubber: Option<[f32; 6]>,
    /// Outline and handle positions of the active tool, image coordinates.
    guides: (Vec<Vec<(f32, f32)>>, Vec<(f32, f32, f32)>),
    /// 變形網格的線段(影像座標)。
    mesh: Vec<[f32; 4]>,
    /// The image grid when shown: style (0 intersections, 1 dots, 2.. lines), x / y spacing, x / y offset.
    grid: Option<[f32; 5]>,
    /// The grid's colour as `0xRRGGBB`, and the colour between the dashes of a double dash.
    grid_color: u32,
    grid_bgcolor: u32,
    /// The transparency checkerboard: the two greys and the size in screen pixels (GIMP's default: mid-tone, medium).
    checks: Option<[f32; 7]>,
    /// View > Display Filters: the packed stack, the gamma and the contrast cycles (see `display_filter` in the tile
    /// shader).
    filter: [f32; 4],
    /// The part of the image the crop frame keeps; the rest is darkened.
    shade: Option<[f32; 5]>,
    /// 螞蟻線的平移(影像座標)。
    ant_shift: [f32; 2],
    /// Translucent filled rectangles in image coordinates (selected text).
    fills: Vec<[f32; 4]>,
    caret: Option<[f32; 4]>,
    line_buffer: Option<(wgpu::Buffer, usize)>,
    started: Option<Instant>,
    scenario: bool,
    announced_ready: bool,
    animate_until: Option<Instant>,

    last_render: Option<Instant>,
    last_work_ms: f32,
    fps_ema: f32,
    hud_at: u64,
    turn: ViewTurn,
    canvas_boundary: bool,
    /// The active layer, in image coordinates (x, y, width, height).
    layer_boundary: Option<[f32; 4]>,
    /// View > Padding Color; `None` = the theme's.
    padding: Option<[f32; 3]>,
}

impl CanvasRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    fn touch(&mut self) {
        self.animate_until = Some(Instant::now() + Duration::from_millis(1500));
    }

    fn build_gpu(device: &wgpu::Device, format: wgpu::TextureFormat) -> Gpu {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("canvas tiles"),
            source: wgpu::ShaderSource::Wgsl(WGSL.into()),
        });
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("canvas tiles"),
            entries: &[
                entry(
                    0,
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(2, wgpu::ShaderStages::FRAGMENT, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("canvas tiles"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                // Engine tiles are premultiplied BGRA; the canvas is opaque so blending is not needed.
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = |filter| {
            device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: filter, min_filter: filter, ..Default::default() })
        };
        let line_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("selection lines"),
            source: wgpu::ShaderSource::Wgsl(LINE_WGSL.into()),
        });
        let line_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[], immediate_size: 0 });
        let line_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("selection lines"),
            layout: Some(&line_layout),
            vertex: wgpu::VertexState {
                module: &line_module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<AntVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &line_module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let dim_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("crop shade"),
            layout: Some(&line_layout),
            vertex: wgpu::VertexState {
                module: &line_module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<AntVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &line_module,
                entry_point: Some("fs_dim"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Gpu { format, line_pipeline, dim_pipeline, pipeline, layout, linear: sampler(wgpu::FilterMode::Linear), nearest: sampler(wgpu::FilterMode::Nearest) }
    }

    fn make_tile(device: &wgpu::Device, gpu: &Gpu, w: u32, h: u32) -> Tile {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tile"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tile uniform"),
            size: 112,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view = texture.create_view(&Default::default());
        let bind = |sampler: &wgpu::Sampler| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("tile"),
                layout: &gpu.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(sampler) },
                ],
            })
        };
        let (bind_linear, bind_nearest) = (bind(&gpu.linear), bind(&gpu.nearest));
        Tile { w, h, texture, uniform, bind_linear, bind_nearest, last_used: 0 }
    }
}

// Frames are deltas. Keep the last write per texture, including keys absent from the last frame.
fn retain_latest_uploads(frames: &mut [app_core::Frame]) {
    if frames.len() > 1 {
        let mut seen = std::collections::HashSet::new();
        for f in frames.iter_mut().rev() {
            f.changed.retain(|tile| seen.insert(tile.key));
        }
    }
}

// A single premultiplied layer can be faded immediately while the exact tiles are in flight.
fn opacity_factor(uploaded: Option<(u64, gimp_engine::LayerId, f32)>, current: Option<(u64, gimp_engine::LayerId, f32)>) -> f32 {
    match (uploaded, current) {
        (Some((from, id, old)), Some((to, next, new))) if to == from + 1 && id == next && old > 0.0 => new / old,
        _ => 1.0,
    }
}

impl GpuRenderer for CanvasRenderer {
    fn prepare(&mut self, _cx: &GpuContext<'_>) {
        let (session, epoch) = crate::workspace().active_with_epoch();
        self.epoch = epoch;
        self.worker = Some(TileWorker::spawn(session));
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        match name {
            "vp" => {
                self.ui_vp = value.and_then(|v| {
                    let a = v.as_array()?;
                    Some([a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32, a.get(2)?.as_f64()? as f32])
                });
                self.touch();
            }
            // Any model change (layer toggled, task progress, ...) must produce a frame.
            "serial" | "redraw" => self.touch(),
            "filter" => {
                let at = |i| value.and_then(|v| v.get(i)).and_then(JsonValue::as_f64).unwrap_or(0.0) as f32;
                self.filter = [at(0), at(1), at(2), at(3)];
                self.touch();
            }
            "brush_cursor" => {
                self.brush_cursor = value.and_then(|v| serde_json::from_value(v.clone()).ok());
            }
            "rubber" => {
                self.rubber = value.and_then(|v| {
                    let a = v.as_array()?;
                    let f = |i: usize| a.get(i).and_then(JsonValue::as_f64).map(|x| x as f32);
                    Some([f(0)?, f(1)?, f(2)?, f(3)?, f(4)?, f(5).unwrap_or(0.0)])
                });
                self.touch();
            }
            "guides" => {
                let point = |p: &JsonValue| Some((p.get(0)?.as_f64()? as f32, p.get(1)?.as_f64()? as f32));
                let points = |v: &JsonValue| v.as_array().map(|a| a.iter().filter_map(point).collect::<Vec<_>>()).unwrap_or_default();
                let lines = value.as_ref().and_then(|v| v.get(0)).and_then(JsonValue::as_array);
                self.guides = (
                    lines.map(|a| a.iter().map(points).collect()).unwrap_or_default(),
                    // 手柄:x、y、形狀(0 方形、1 圓、2 被選取的錨點)。
                    value
                        .as_ref()
                        .and_then(|v| v.get(1))
                        .and_then(JsonValue::as_array)
                        .map(|a| a.iter().filter_map(|p| Some((p.get(0)?.as_f64()? as f32, p.get(1)?.as_f64()? as f32, p.get(2).and_then(JsonValue::as_f64).unwrap_or(0.0) as f32))).collect())
                        .unwrap_or_default(),
                );
                self.shade = value.as_ref().and_then(|v| v.get(2)).and_then(JsonValue::as_array).and_then(|a| {
                    let f = |i: usize| a.get(i).and_then(JsonValue::as_f64).map(|x| x as f32);
                    Some([f(0)?, f(1)?, f(2)?, f(3)?, f(4)?])
                });
                self.mesh = value
                    .as_ref()
                    .and_then(|v| v.get(6))
                    .and_then(JsonValue::as_array)
                    .map(|a| {
                        let at = |v: &JsonValue| v.as_i64().unwrap_or(0) as f32 / 4.0;
                        a.chunks_exact(4).map(|s| [at(&s[0]), at(&s[1]), at(&s[2]), at(&s[3])]).collect()
                    })
                    .unwrap_or_default();
                self.ant_shift = value.as_ref().and_then(|v| v.get(5)).map_or([0.0; 2], |v| std::array::from_fn(|i| v.get(i).and_then(JsonValue::as_f64).unwrap_or(0.0) as f32));
                self.fills = value
                    .as_ref()
                    .and_then(|v| v.get(3))
                    .and_then(JsonValue::as_array)
                    .map(|a| a.iter().filter_map(|r| { let f = |i: usize| r.get(i).and_then(JsonValue::as_f64).map(|x| x as f32); Some([f(0)?, f(1)?, f(2)?, f(3)?]) }).collect())
                    .unwrap_or_default();
                self.caret = value.as_ref().and_then(|v| v.get(4)).and_then(JsonValue::as_array).and_then(|a| {
                    let f = |i: usize| a.get(i).and_then(JsonValue::as_f64).map(|x| x as f32);
                    Some([f(0)?, f(1)?, f(2)?, f(3)?])
                });
                self.touch();
            }
            "grid" => {
                let part = |i: usize, default: u64| value.as_ref().and_then(|v| v.get(i)).and_then(JsonValue::as_u64).unwrap_or(default) as u32;
                (self.grid_color, self.grid_bgcolor) = (part(5, 0), part(6, 0xff_ffff));
                self.grid = value.and_then(|v| {
                    let a = v.as_array()?;
                    let f = |i: usize| a.get(i).and_then(JsonValue::as_f64).map(|x| x as f32);
                    Some([f(0)?, f(1)?, f(2)?, f(3)?, f(4)?])
                });
                self.touch();
            }
            "view" => {
                let a = value.and_then(|v| v.as_array().cloned()).unwrap_or_default();
                let n = |i: usize| a.get(i).and_then(JsonValue::as_f64).map(|x| x as f32);
                self.turn = ViewTurn { angle: n(0).unwrap_or(0.0), flip_h: n(1) == Some(1.0), flip_v: n(2) == Some(1.0) };
                self.canvas_boundary = n(3) == Some(1.0);
                self.layer_boundary = n(4).and_then(|x| Some([x, n(5)?, n(6)?, n(7)?]));
                self.padding = n(8).and_then(|r| Some([r, n(9)?, n(10)?]));
                self.mute = n(11) == Some(1.0);
                self.touch();
            }
            "checks" => {
                // [transparency-type, transparency-size, custom colour 1 r g b, custom colour 2 r g b] of `gimpdisplayconfig.c`.
                let a = value.and_then(|v| v.as_array().cloned()).unwrap_or_default();
                let n = |i: usize| a.get(i).and_then(JsonValue::as_u64).unwrap_or(1) as usize;
                let f = |i: usize| a.get(i).and_then(JsonValue::as_f64).unwrap_or(0.5) as f32;
                self.checks = Some(checks_of(n(0), n(1), [[f(2), f(3), f(4)], [f(5), f(6), f(7)]]));
                self.touch();
            }
            "scenario" => self.scenario = value.and_then(JsonValue::as_bool).unwrap_or(false),
            _ => {}
        }
    }

    fn animating(&self) -> bool {
        self.scenario
            || self.rubber.is_some()
            || !self.guides.0.is_empty()
            || self.shade.is_some()
            || crate::session().model().selection_bounds.is_some()
            || self.animate_until.is_some_and(|t| Instant::now() < t)
            || crate::session().model().task.is_some()
            || crate::session().host().region_preview().is_some()
    }

    fn render(&mut self, frame: &mut GpuFrame<'_>) {
        let started = Instant::now();
        let (session, epoch) = crate::workspace().active_with_epoch();
        let (device, queue) = (frame.device().clone(), frame.queue().clone());
        let format = frame.format();
        // Everything is laid out in the unturned view, the rectangle the screen falls into once turned back; the tile
        // shader and the last step of the line vertices turn it onto the screen.
        let screen = (frame.width() as f32, frame.height() as f32);
        let turn = self.turn;
        let (vw, vh) = turn.bounds(screen);
        let shift = ((vw - screen.0) / 2.0, (vh - screen.1) / 2.0);
        let scale = frame.scale();

        if let Some(prev) = self.last_render {
            let dt = started.duration_since(prev).as_secs_f32() * 1000.0;
            self.fps_ema = if self.fps_ema == 0.0 { 1000.0 / dt } else { self.fps_ema * 0.9 + 100.0 / dt };
        }
        self.last_render = Some(started);
        session.frame_tick();

        if self.gpu.as_ref().is_none_or(|g| g.format != format) {
            self.gpu = Some(Self::build_gpu(&device, format));
            self.tiles.clear();
        }

        let (iw, ih) = session.image_size();
        let mut vp = match self.ui_vp {
            Some([z, px, py]) => Viewport { zoom: z * scale, pan_x: px * scale, pan_y: py * scale },
            None => crate::fit_with_margin(iw as f32, ih as f32, screen.0, screen.1, crate::theme::FIT_MARGIN * scale),
        };
        vp.pan_by(shift.0, shift.1);
        // Another document became active: pull its tiles instead, and drop the textures of the previous one.
        if self.epoch != epoch {
            self.epoch = epoch;
            self.worker = Some(TileWorker::spawn(session.clone()));
            self.tiles.clear();
            self.visible.clear();
            self.uploaded_opacity = None;
        }
        let worker = self.worker.as_ref().expect("prepared");
        worker.set_view(vp, (vw, vh));

        self.frame_no += 1;
        let frame_no = self.frame_no;
        let gpu = self.gpu.as_ref().expect("gpu");

        // Upload tiles the worker finished.
        let mut uploads = 0;
        let model = session.model();
        let opacity = match model.layers.as_slice() {
            [l] if l.visible && !l.group && !l.has_mask && l.blend == gimp_engine::BlendMode::Normal
                && !model.quick_mask && model.channels.is_empty() && model.components.visible[3] => Some((model.revision, l.id, l.opacity)),
            _ => None,
        };
        let mut frames = worker.poll();
        retain_latest_uploads(&mut frames);
        for f in frames {
            for t in &f.changed {
                let tile = match self.tiles.get_mut(&t.key) {
                    Some(tile) if (tile.w, tile.h) == (t.width, t.height) => tile,
                    _ => self.tiles.entry(t.key).insert_entry(Self::make_tile(&device, gpu, t.width, t.height)).into_mut(),
                };
                queue.write_texture(
                    tile.texture.as_image_copy(),
                    &t.data,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(t.width * 4), rows_per_image: Some(t.height) },
                    wgpu::Extent3d { width: t.width, height: t.height, depth_or_array_layers: 1 },
                );
                uploads += 1;
            }
            self.uploaded_opacity = opacity.filter(|(revision, _, _)| *revision == f.revision);
            self.level = f.level;
            self.origin = f.origin;
            self.visible = f.visible;
            session.presented(f.revision, f.pulled_at);
            if !self.announced_ready {
                self.announced_ready = true;
                frame.emit("ready", serde_json::json!({}));
            }
        }

        if uploads > 0 {
            crate::note_upload();
        }

        // Position and draw the visible tiles.
        let step = (1u32 << self.level) as f32;
        let alpha = opacity_factor(self.uploaded_opacity, opacity);
        let mut drawn = Vec::with_capacity(self.visible.len());
        for key in &self.visible {
            let Some(tile) = self.tiles.get_mut(key) else { continue };
            tile.last_used = frame_no;
            let (ox, oy) = ((key.tx * TILE) as f32, (key.ty * TILE) as f32);
            let origin = (self.origin.0 as f32, self.origin.1 as f32);
            let to_screen = |lx: f32, ly: f32| ((lx * step + origin.0) * vp.zoom + vp.pan_x, (ly * step + origin.1) * vp.zoom + vp.pan_y);
            let (sx, sy) = to_screen(ox, oy);
            let (ex, ey) = to_screen(ox + tile.w as f32, oy + tile.h as f32);
            let checks = self.checks.unwrap_or_else(|| checks_of(1, 1, [[0.6; 3], [0.4; 3]]));
            let m = turn.matrix();
            let data: [f32; 28] = [sx, sy, ex - sx, ey - sy, screen.0, screen.1, scale, self.filter[0], checks[0], checks[1], checks[2], checks[6], checks[3], checks[4], checks[5], self.filter[1], m[0], m[1], m[2], m[3], vw / 2.0, vh / 2.0, screen.0 / 2.0, screen.1 / 2.0, alpha, self.filter[2], self.filter[3], 0.0];
            queue.write_buffer(&tile.uniform, 0, f32s_as_bytes(&data));
            drawn.push(*key);
        }

        // Marching ants for the selection, plus the rubber band of a drag in progress.
        let started_at = *self.started.get_or_insert(started);
        let phase = started.duration_since(started_at).as_secs_f32() * ants_speed() * scale;
        let mut lines: Vec<AntVertex> = Vec::new();
        let to_px = |x: f32, y: f32| (x * vp.zoom + vp.pan_x, y * vp.zoom + vp.pan_y);
        let half = 0.5 * scale.max(1.0);
        // Show All: the edges of the canvas (GIMP's canvas boundary).
        if model.show_all {
            let ((l, t), (r, b)) = (to_px(0.0, 0.0), to_px(iw as f32, ih as f32));
            let ndc = |p: (f32, f32)| [p.0 / vw * 2.0 - 1.0, 1.0 - p.1 / vh * 2.0];
            for (a, c) in [((l, t), (r, t)), ((l, b), (r, b)), ((l, t), (l, b)), ((r, t), (r, b))] {
                let q = [(a.0 - half, a.1 - half), (a.0 - half, c.1 + half), (c.0 + half, a.1 - half), (c.0 + half, c.1 + half)];
                for i in [0, 1, 2, 2, 1, 3] {
                    lines.push(AntVertex { pos: ndc(q[i]), shade: 0.0 });
                }
            }
        }
        for f in &self.fills {
            let (a, b) = (to_px(f[0], f[1]), to_px(f[2], f[3]));
            let ndc = |p: (f32, f32)| [p.0 / vw * 2.0 - 1.0, 1.0 - p.1 / vh * 2.0];
            let q = [(a.0, a.1), (a.0, b.1), (b.0, a.1), (b.0, b.1)];
            for i in [0, 1, 2, 2, 1, 3] {
                lines.push(AntVertex { pos: ndc(q[i]), shade: 4.0 });
            }
        }
        // The insertion point: a black bar 2 pixels wide on a white halo, so it shows on any background.
        if let Some([x0, y0, x1, y1]) = self.caret {
            let ndc = |p: (f32, f32)| [p.0 / vw * 2.0 - 1.0, 1.0 - p.1 / vh * 2.0];
            let at = |x: f32, y: f32| (x * vp.zoom + vp.pan_x, y * vp.zoom + vp.pan_y);
            let (a, b) = (at(x0, y0), at(x1, y1));
            for (half_w, shade) in [(2.0 * scale, 3.0), (1.0 * scale, 0.0)] {
                // Widened across the segment (upright or, in vertical text, lying).
                let (dx, dy) = if x0 == x1 { (half_w, 0.0) } else { (0.0, half_w) };
                let q = [(a.0 - dx, a.1 - dy), (b.0 - dx, b.1 - dy), (a.0 + dx, a.1 + dy), (b.0 + dx, b.1 + dy)];
                for i in [0, 1, 2, 2, 1, 3] {
                    lines.push(AntVertex { pos: ndc(q[i]), shade });
                }
            }
        }
        // Bottom to top: layers, grid, then the selection, the rubber band and the guides, so a frame on a grid line stays visible.
        if let Some([style, xs, ys, xo, yo]) = self.grid {
            // Unlike GIMP (which stops drawing a direction below 2 screen pixels), a grid too dense for the zoom is drawn
            // every n-th line, n the smallest whole number that keeps the lines `GRID_MIN_PX` apart; the lines stay on the
            // grid, and snapping uses the same ones.
            let min_px = GRID_MIN_PX * scale as f64;
            let (xs, ys) = (xs * app_core::tool::guides::grid_multiplier(xs as f64, vp.zoom as f64, min_px) as f32, ys * app_core::tool::guides::grid_multiplier(ys as f64, vp.zoom as f64, min_px) as f32);
            let grid_start = lines.len();
            let (vert, horz) = (xs > 0.0, ys > 0.0);
            let (x0, y0) = (((-vp.pan_x) / vp.zoom).max(0.0), ((-vp.pan_y) / vp.zoom).max(0.0));
            let (x1, y1) = (((vw - vp.pan_x) / vp.zoom).min(iw as f32), ((vh - vp.pan_y) / vp.zoom).min(ih as f32));
            let first = |lo: f32, off: f32, step: f32| off + ((lo - off) / step).ceil() * step;
            let xs_at: Vec<f32> = if vert { std::iter::successors(Some(first(x0, xo, xs)), |x| Some(x + xs)).take_while(|x| *x <= x1).take(4000).collect() } else { vec![] };
            let ys_at: Vec<f32> = if horz { std::iter::successors(Some(first(y0, yo, ys)), |y| Some(y + ys)).take_while(|y| *y <= y1).take(4000).collect() } else { vec![] };
            // One black quad per solid line (a dashed line would cost a quad every 4 pixels, and a fine grid over a big
            // image made each frame slow); only the dashed styles go through `push_dashes`, with their own cap.
            let ndc = |p: (f32, f32)| [p.0 / vw * 2.0 - 1.0, 1.0 - p.1 / vh * 2.0];
            let mut seg = |a: (f32, f32), b: (f32, f32), dashed: bool| {
                let (a, b) = (to_px(a.0, a.1), to_px(b.0, b.1));
                if dashed {
                    let cap = MAX_LINE_VERTICES.min(lines.len() + 40_000);
                    push_dashes(&mut lines, &[a, b], 0.0, half, (vw, vh), cap);
                } else if lines.len() < MAX_LINE_VERTICES {
                    // The half width goes sideways of the line: x for a vertical one, y for a horizontal one.
                    let n0 = if a.0 == b.0 { (half, 0.0) } else { (0.0, half) };
                    let q = [(a.0 + n0.0, a.1 + n0.1), (a.0 - n0.0, a.1 - n0.1), (b.0 + n0.0, b.1 + n0.1), (b.0 - n0.0, b.1 - n0.1)];
                    for i in [0, 1, 2, 2, 1, 3] {
                        lines.push(AntVertex { pos: ndc(q[i]), shade: 0.0 });
                    }
                }
            };
            if style < 0.5 {
                // Intersections: a cross of two pixels on every side.
                let arm = 2.0 / vp.zoom;
                for &x in &xs_at {
                    for &y in &ys_at {
                        seg((x - arm, y), (x + arm, y), false);
                        seg((x, y - arm), (x, y + arm), false);
                    }
                }
            } else if style < 1.5 {
                // Dots: one pixel (a segment this short would be dropped by the dash code, so it is a plain quad).
                for &x in &xs_at {
                    for &y in &ys_at {
                        seg((x, y), (x + 1.0 / vp.zoom, y), false);
                    }
                }
            } else {
                let dashed = style > 2.5;
                for &x in &xs_at {
                    seg((x, y0), (x, y1), dashed);
                }
                for &y in &ys_at {
                    seg((x0, y), (x1, y), dashed);
                }
            }
            // The grid is half transparent (shade 2 = black, 3 = white in the line shader).
            // The dash code alternates shade 0 and 1: on/off dashes drop the second, double dashes paint it in the
            // background colour.
            if (2.5..3.5).contains(&style) {
                let mut at = grid_start;
                for i in grid_start..lines.len() {
                    if lines[i].shade < 0.5 {
                        lines[at] = lines[i];
                        at += 1;
                    }
                }
                lines.truncate(at);
            }
            let tint = |color: u32| match color {
                0 => 2.0,
                0xff_ffff => 3.0,
                _ => -(1.0 + color as f32),
            };
            for v in &mut lines[grid_start..] {
                v.shade = if v.shade < 0.5 { tint(self.grid_color) } else { tint(self.grid_bgcolor) };
            }
        }
        // The crop frame stands for the selection (it starts as the selection's bounds), so the ants are not drawn
        // under it: two outlines at once would look like a duplicate.
        if model.selection_bounds.is_some() && model.show_selection && self.shade.is_none() {
            let outline = session.selection_outline_ready();
            for l in &outline.loops {
                let pts: Vec<(f32, f32)> = l.iter().map(|p| to_px(p.x as f32 + self.ant_shift[0], p.y as f32 + self.ant_shift[1])).collect();
                push_dashes(&mut lines, &pts, phase, half, (vw, vh), CONTENT_LINE_VERTICES);
            }
        }
        // The floating selection's own boundary.
        if model.show_selection {
            if let Some(outline) = session.floating_outline_ready() {
                for l in &outline.loops {
                    let pts: Vec<(f32, f32)> = l.iter().map(|p| to_px(p.x as f32, p.y as f32)).collect();
                    push_dashes(&mut lines, &pts, phase, half, (vw, vh), MAX_LINE_VERTICES);
                }
            }
        }
        // The region a wand drag would select.
        if let Some(outline) = session.region_preview() {
            if session.host().option_values().is_some_and(|(_, o)| o.bool("draw-mask") == Some(true)) {
                let ndc = |p: (f32, f32)| [p.0 / vw * 2.0 - 1.0, 1.0 - p.1 / vh * 2.0];
                for [x0, y0, x1, y1] in outline_spans(&outline.loops) {
                    if lines.len() + 6 > MAX_LINE_VERTICES {
                        break;
                    }
                    let (a, b) = (to_px(x0 as f32, y0 as f32), to_px(x1 as f32, y1 as f32));
                    let q = [a, (b.0, a.1), (a.0, b.1), b];
                    for i in [0, 1, 2, 2, 1, 3] {
                        lines.push(AntVertex { pos: ndc(q[i]), shade: 4.0 });
                    }
                }
            }
            for l in &outline.loops {
                let pts: Vec<(f32, f32)> = l.iter().map(|p| to_px(p.x as f32, p.y as f32)).collect();
                push_dashes(&mut lines, &pts, phase, half, (vw, vh), MAX_LINE_VERTICES);
            }
        }
        if let Some([kind, x0, y0, x1, y1, radius]) = self.rubber {
            let pts: Vec<(f32, f32)> = if kind > 1.5 {
                app_core::tool::builtin::select::round_rect_outline((x0, y0), (x1, y1), radius)
                    .into_iter()
                    .map(|(x, y)| to_px(x, y))
                    .collect()
            } else if kind < 0.5 {
                // Same corner order and direction as the selection outline (left edge down first), so the dashes
                // of the band and of the ants that replace it line up.
                let (lx, rx, ty, by) = (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1));
                vec![to_px(lx, ty), to_px(lx, by), to_px(rx, by), to_px(rx, ty)]
            } else {
                let (cx, cy, rx, ry) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (x1 - x0).abs() / 2.0, (y1 - y0).abs() / 2.0);
                (0..128)
                    .map(|i| {
                        let a = i as f32 / 128.0 * std::f32::consts::TAU;
                        to_px(cx + rx * a.cos(), cy + ry * a.sin())
                    })
                    .collect()
            };
            // Marching like the ants (same phase), so the hand-over is not a jump in the dash pattern.
            push_dashes(&mut lines, &pts, phase, half, (vw, vh), MAX_LINE_VERTICES);
        }
        // View > Show Canvas Boundary / Show Layer Boundary.
        let mut boundary = |r: [f32; 4], shade: f32| {
            let (a, b) = (to_px(r[0], r[1]), to_px(r[0] + r[2], r[1] + r[3]));
            push_boundary(&mut lines, a, b, shade, half, (vw, vh), 4.0 * scale.max(1.0));
        };
        if self.canvas_boundary {
            boundary([0.0, 0.0, iw as f32, ih as f32], 6.0);
        }
        if let Some(r) = self.layer_boundary {
            boundary(r, 5.0);
        }
        for s in &self.mesh {
            if lines.len() + 6 > CONTENT_LINE_VERTICES {
                break;
            }
            let (a, b) = (to_px(s[0], s[1]), to_px(s[2], s[3]));
            let len = (b.0 - a.0).hypot(b.1 - a.1);
            if len <= 1e-3 {
                continue;
            }
            let n = (-(b.1 - a.1) / len * half, (b.0 - a.0) / len * half);
            let ndc = |p: (f32, f32)| [p.0 / vw * 2.0 - 1.0, 1.0 - p.1 / vh * 2.0];
            let q = [(a.0 + n.0, a.1 + n.1), (a.0 - n.0, a.1 - n.1), (b.0 + n.0, b.1 + n.1), (b.0 - n.0, b.1 - n.1)];
            for i in [0, 1, 2, 2, 1, 3] {
                lines.push(AntVertex { pos: ndc(q[i]), shade: 7.0 });
            }
        }
        for line in &self.guides.0 {
            let pts: Vec<(f32, f32)> = line.iter().map(|p| to_px(p.0, p.1)).collect();
            push_dashes(&mut lines, &pts, phase, half, (vw, vh), MAX_LINE_VERTICES);
        }
        // Handles keep their size on screen.
        for at in &self.guides.1 {
            let (x, y) = to_px(at.0, at.1);
            let r = 5.0 * scale.max(1.0);
            let square = |r: f32| [(x - r, y - r), (x - r, y + r), (x + r, y + r), (x + r, y - r), (x - r, y - r)];
            let circle = |r: f32| -> Vec<(f32, f32)> { (0..=16).map(|i| { let a = i as f32 * std::f32::consts::TAU / 16.0; (x + r * a.cos(), y + r * a.sin()) }).collect() };
            match at.2 as u32 {
                // A sample point: a cross with a small square at its centre.
                3 => {
                    let arm = 9.0 * scale.max(1.0);
                    push_dashes(&mut lines, &[(x - arm, y), (x + arm, y)], phase, half, (vw, vh), MAX_LINE_VERTICES);
                    push_dashes(&mut lines, &[(x, y - arm), (x, y + arm)], phase, half, (vw, vh), MAX_LINE_VERTICES);
                    push_dashes(&mut lines, &square(2.0), phase, half, (vw, vh), MAX_LINE_VERTICES);
                }
                1 => push_dashes(&mut lines, &circle(r), phase, half, (vw, vh), MAX_LINE_VERTICES),
                // The centre of a text box (drag to move it): a circle with a cross through it.
                4 => {
                    let arm = 9.0 * scale.max(1.0);
                    push_dashes(&mut lines, &circle(r), phase, half, (vw, vh), MAX_LINE_VERTICES);
                    push_dashes(&mut lines, &[(x - arm, y), (x + arm, y)], phase, half, (vw, vh), MAX_LINE_VERTICES);
                    push_dashes(&mut lines, &[(x, y - arm), (x, y + arm)], phase, half, (vw, vh), MAX_LINE_VERTICES);
                }
                2 => {
                    push_dashes(&mut lines, &square(r), phase, half, (vw, vh), MAX_LINE_VERTICES);
                    push_dashes(&mut lines, &square(r * 0.5), phase, half, (vw, vh), MAX_LINE_VERTICES);
                }
                _ => push_dashes(&mut lines, &square(r), phase, half, (vw, vh), MAX_LINE_VERTICES),
            }
        }
        if let Some([x, y, r]) = self.brush_cursor {
            let circle: Vec<_> = (0..128).map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 128.0;
                ((x + r * a.cos()) * scale + shift.0, (y + r * a.sin()) * scale + shift.1)
            }).collect();
            push_dashes(&mut lines, &circle, 0.0, half, (vw, vh), MAX_LINE_VERTICES);
            // A tiny brush would be a dot; add a crosshair so the cursor stays visible.
            if r * scale < 8.0 {
                let (cx, cy, arm) = (x * scale + shift.0, y * scale + shift.1, 6.0);
                for seg in [[(cx - arm, cy), (cx + arm, cy)], [(cx, cy - arm), (cx, cy + arm)]] {
                    push_dashes(&mut lines, &seg, 0.0, half, (vw, vh), MAX_LINE_VERTICES);
                }
            }
        }
        lines.truncate(lines.len() / 6 * 6);
        // The darkened area comes first in the buffer: the image minus the crop frame, as up to four rectangles.
        let mut dim: Vec<AntVertex> = Vec::new();
        if let Some([sx0, sy0, sx1, sy1, opacity]) = self.shade {
            let ((ix0, iy0), (ix1, iy1)) = (to_px(0.0, 0.0), to_px(iw as f32, ih as f32));
            let (hx0, hy0) = to_px(sx0.min(sx1), sy0.min(sy1));
            let (hx1, hy1) = to_px(sx0.max(sx1), sy0.max(sy1));
            let (hx0, hx1) = (hx0.clamp(ix0, ix1), hx1.clamp(ix0, ix1));
            let (hy0, hy1) = (hy0.clamp(iy0, iy1), hy1.clamp(iy0, iy1));
            let ndc = |x: f32, y: f32| [x / vw * 2.0 - 1.0, 1.0 - y / vh * 2.0];
            let mut quad = |x0: f32, y0: f32, x1: f32, y1: f32| {
                if x1 > x0 && y1 > y0 {
                    let v = |x, y| AntVertex { pos: ndc(x, y), shade: opacity };
                    dim.extend([v(x0, y0), v(x0, y1), v(x1, y1), v(x0, y0), v(x1, y1), v(x1, y0)]);
                }
            };
            quad(ix0, iy0, ix1, hy0);
            quad(ix0, hy1, ix1, iy1);
            quad(ix0, hy0, hx0, hy1);
            quad(hx1, hy0, ix1, hy1);
        }
        if self.mute && self.shade.is_none() {
            let target = app_core::paintable::target(&model, (iw, ih));
            let outline = model.selection_bounds.is_some().then(|| session.selection_outline_ready());
            let current = self.muted.of.as_ref().is_some_and(|(t, size, o)| {
                *t == target && *size == (iw, ih) && o.as_ref().map(std::sync::Arc::as_ptr) == outline.as_ref().map(std::sync::Arc::as_ptr)
            });
            if !current {
                let spans: Vec<[i32; 4]> = match (target, &outline) {
                    (None, _) => Vec::new(),
                    // 外框還是空的(計算中):只照圖層的範圍。
                    (Some(t), Some(o)) if !o.loops.is_empty() => outline_spans(&o.loops)
                        .into_iter()
                        .map(|s| [s[0].max(t[0]), s[1].max(t[1]), s[2].min(t[2]), s[3].min(t[3])])
                        .filter(|s| s[0] < s[2] && s[1] < s[3])
                        .collect(),
                    (Some(t), _) => vec![t],
                };
                self.muted = Muted { rects: unpaintable([0, 0, iw as i32, ih as i32], &spans), of: Some((target, (iw, ih), outline)) };
            }
            if self.muted.rects.len() <= MAX_MUTED_RECTS {
                let ndc = |p: (f32, f32)| [p.0 / vw * 2.0 - 1.0, 1.0 - p.1 / vh * 2.0];
                for r in &self.muted.rects {
                    let (a, b) = (to_px(r[0] as f32, r[1] as f32), to_px(r[2] as f32, r[3] as f32));
                    let v = |p| AntVertex { pos: ndc(p), shade: MUTE_OPACITY };
                    dim.extend([v(a), v((a.0, b.1)), v(b), v(a), v(b), v((b.0, a.1))]);
                }
            }
        }
        let dim_count = dim.len();
        lines.splice(0..0, dim);
        if !turn.is_identity() {
            for v in &mut lines {
                let p = ((v.pos[0] + 1.0) / 2.0 * vw - shift.0, (1.0 - v.pos[1]) / 2.0 * vh - shift.1);
                let q = turn.turn(p, screen);
                v.pos = [q.0 / screen.0 * 2.0 - 1.0, 1.0 - q.1 / screen.1 * 2.0];
            }
        }
        let line_count = lines.len();
        if line_count > 0 {
            let bytes = line_count * std::mem::size_of::<AntVertex>();
            if self.line_buffer.as_ref().is_none_or(|(_, cap)| *cap < bytes) {
                let cap = bytes.next_power_of_two().max(64 * 1024);
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("selection lines"),
                    size: cap as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.line_buffer = Some((buffer, cap));
            }
            let (buf, _) = self.line_buffer.as_ref().expect("buffer");
            // SAFETY: `AntVertex` is `repr(C)` with only f32 fields.
            let raw = unsafe { std::slice::from_raw_parts(lines.as_ptr().cast::<u8>(), bytes) };
            queue.write_buffer(buf, 0, raw);
        }

        {
            let target = frame.target().clone();
            let mut pass = frame.encoder().begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("canvas"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear({
                            let v = if crate::theme::is_light() { 0.8 } else if crate::theme::mode() == crate::theme::ThemeMode::Gray { 0.33 } else { 0.17 };
                            let [r, g, b] = self.padding.unwrap_or([v; 3]).map(f64::from);
                            wgpu::Color { r, g, b, a: 1.0 }
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&gpu.pipeline);
            let nearest = vp.zoom >= 1.0;
            for key in &drawn {
                let tile = &self.tiles[key];
                pass.set_bind_group(0, if nearest { &tile.bind_nearest } else { &tile.bind_linear }, &[]);
                pass.draw(0..6, 0..1);
            }
            if line_count > 0 {
                if let Some((buf, _)) = &self.line_buffer {
                    pass.set_vertex_buffer(0, buf.slice(..));
                    if dim_count > 0 {
                        pass.set_pipeline(&gpu.dim_pipeline);
                        pass.draw(0..dim_count as u32, 0..1);
                    }
                    if line_count > dim_count {
                        pass.set_pipeline(&gpu.line_pipeline);
                        pass.draw(dim_count as u32..line_count as u32, 0..1);
                    }
                }
            }
        }

        // Evict textures unused for ~4 s and tell the worker to resend them if they are needed again.
        let stale: Vec<DisplayTileKey> =
            self.tiles.iter().filter(|(_, t)| frame_no.saturating_sub(t.last_used) > 240).map(|(k, _)| *k).collect();
        for k in &stale {
            self.tiles.remove(k);
        }
        worker.forget(stale);

        self.last_work_ms = started.elapsed().as_secs_f32() * 1000.0;
        if frame_no >= self.hud_at {
            self.hud_at = frame_no + 20;
            frame.emit(
                "hud",
                serde_json::json!({
                    "text": format!(
                        "{:.0}%  level {}  tiles {}  uploads {uploads}  render {:.2} ms  {:.0} fps  rev {}",
                        vp.zoom / scale * 100.0,
                        self.level,
                        self.tiles.len(),
                        self.last_work_ms,
                        self.fps_ema,
                        model.revision,
                    ),
                    "zoom": vp.zoom / scale * 100.0
                }),
            );
        }
    }
}

/// The outline of an axis-aligned rectangle in dashes alternating black and `shade`, only the part inside the view.
fn push_boundary(lines: &mut Vec<AntVertex>, a: (f32, f32), b: (f32, f32), shade: f32, half: f32, view: (f32, f32), dash: f32) {
    let (x0, x1, y0, y1) = (a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1));
    let ndc = |x: f32, y: f32| [x / view.0 * 2.0 - 1.0, 1.0 - y / view.1 * 2.0];
    // (along x?, fixed coordinate, from, to)
    for (horizontal, at, from, to) in [(true, y0, x0, x1), (true, y1, x0, x1), (false, x0, y0, y1), (false, x1, y0, y1)] {
        let (side, len) = if horizontal { (view.1, view.0) } else { (view.0, view.1) };
        if at < -half || at > side + half {
            continue;
        }
        // Starting on a whole dash keeps the pattern still while panning past an edge.
        let mut p = from + ((-from).max(0.0) / (2.0 * dash)).floor() * 2.0 * dash;
        while p < to.min(len) && lines.len() < MAX_LINE_VERTICES {
            for (start, colour) in [(p, shade), (p + dash, 0.0)] {
                let end = (start + dash).min(to);
                if end <= start {
                    continue;
                }
                let (qx0, qy0, qx1, qy1) = if horizontal { (start, at - half, end, at + half) } else { (at - half, start, at + half, end) };
                for (x, y) in [(qx0, qy0), (qx0, qy1), (qx1, qy0), (qx1, qy0), (qx0, qy1), (qx1, qy1)] {
                    lines.push(AntVertex { pos: ndc(x, y), shade: colour });
                }
            }
            p += 2.0 * dash;
        }
    }
}

/// 棋盤格的兩個顏色(各 r g b)與格子邊長,排成 `[c1 r g b, c2 r g b, 邊長]`。顏色是 `gimp_checks_get_colors`(`gimpchecks.h`:
/// Light 1.0 / 0.8、Mid-tone 0.6 / 0.4、Dark 0.2 / 0.0、White only 1.0、Gray only 0.5、Black only 0.0,R'G'B';Custom 用
/// `transparency-custom-color1/2`,預設同 Mid-tone);邊長是 `1 << (size + 2)`(`gimpdisplayshell-draw.c`)。
pub fn checks_of(kind: usize, size: usize, custom: [[f32; 3]; 2]) -> [f32; 7] {
    let (a, b) = match kind {
        0 => ([1.0; 3], [0.8; 3]),
        2 => ([0.2; 3], [0.0; 3]),
        3 => ([1.0; 3], [1.0; 3]),
        4 => ([0.5; 3], [0.5; 3]),
        5 => ([0.0; 3], [0.0; 3]),
        6 => (custom[0], custom[1]),
        _ => ([0.6; 3], [0.4; 3]),
    };
    [a[0], a[1], a[2], b[0], b[1], b[2], (1u32 << (size.min(2) + 2)) as f32]
}

fn f32s_as_bytes(v: &[f32]) -> &[u8] {
    // SAFETY: f32 has no padding and every bit pattern is a valid u8.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast::<u8>(), std::mem::size_of_val(v)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpaintable_is_the_canvas_minus_the_selected_bands() {
        assert_eq!(unpaintable([0, 0, 10, 10], &[[0, 0, 10, 10]]), Vec::<[i32; 4]>::new());
        assert_eq!(unpaintable([0, 0, 10, 10], &[]), vec![[0, 0, 10, 10]]);
        assert_eq!(unpaintable([0, 0, 10, 10], &[[2, 3, 4, 6], [6, 3, 12, 6]]), vec![[0, 0, 10, 3], [0, 3, 2, 6], [4, 3, 6, 6], [0, 6, 10, 10]]);
    }

    #[test]
    fn opacity_preview_stops_when_exact_tiles_arrive() {
        let id = gimp_engine::LayerId(1);
        let next = Some((2, id, 0.25));
        assert_eq!(opacity_factor(Some((1, id, 1.0)), next), 0.25);
        assert_eq!(opacity_factor(next, next), 1.0);
        assert_eq!(opacity_factor(Some((1, id, 0.0)), next), 1.0);
        assert_eq!(opacity_factor(None, next), 1.0);
    }

    #[test]
    fn uploads_keep_unique_tiles_and_latest_version() {
        let tile = |tx, version| app_core::Tile {
            key: DisplayTileKey { level: 0, tx, ty: 0 },
            version,
            width: 1,
            height: 1,
            data: vec![0; 4].into(),
        };
        let frame = |changed| app_core::Frame {
            level: 0,
            origin: (0, 0),
            revision: 1,
            changed,
            visible: vec![],
            pulled_at: Instant::now(),
        };
        let mut frames = [frame(vec![tile(0, 1), tile(1, 1)]), frame(vec![tile(0, 2)])];
        retain_latest_uploads(&mut frames);
        let uploads: Vec<_> = frames.iter().flat_map(|f| &f.changed).map(|t| (t.key.tx, t.version)).collect();
        assert_eq!(uploads, [(1, 1), (0, 2)]);
    }

    /// 兩支 WGSL 都要能通過 naga 驗證(著色器寫錯時 wgpu 在執行時才報錯,畫布整片不畫)。
    #[test]
    fn the_shaders_are_valid_wgsl() {
        for (name, src) in [("tile", WGSL), ("line", LINE_WGSL)] {
            let module = wgpu::naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
            wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::all())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        }
    }
}
