//! GPU 合成效益驗證(headless,不開視窗)。
//!
//! 用 compute shader 在 GPU 上合成與 `gimp-cli bench-view` 相同的文件(6000×4000、10 層全配置、每 3 層一層 Multiply),
//! 量測:初次上傳、重新合成(切換圖層、改不透明度)、局部筆劃更新、回讀成本;並把全解析度結果與 CPU 引擎逐像素比對。
//!
//!   gpu-composite [--size WxH] [--view WxH] [--layers N] [--repeat N] [--noise] [--no-compare]
//!
//! `--noise`:圖層內容改為逐像素雜訊(預設是純色,與引擎的 Fill 相同,才能比對正確性;雜訊用來確認純色沒有讓 GPU 偷跑)。

use std::future::Future;
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use gimp_engine::command::{LayerPatch, LayerPosition};
use gimp_engine::render::{RenderRequest, TilePixels};
use gimp_engine::{
    BlendMode, BlendSpace, ColorSpace, Command, DisplayFormat, Engine, LayerKind, PixelFormat, Rect, Rgba, Size,
};
use gimp_engine_mem::MemEngine;
use nsh_gpu::wgpu;

const SHADER: &str = r#"
struct U { out_w: u32, out_h: u32, layers: u32, src_w: u32, src_h: u32, sx: f32, sy: f32, pad: u32 };
struct P { op16: u32, mode: u32, visible: u32, pad: u32 };
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var<storage, read> params: array<P>;
@group(0) @binding(2) var layers: texture_2d_array<f32>;
@group(0) @binding(3) var out_tex: texture_storage_2d<rgba8unorm, write>;

fn d255(x: u32) -> u32 { let y = x + 128u; return (y + (y >> 8u)) >> 8u; }

@compute @workgroup_size(16, 8)
fn main(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= u.out_w || g.y >= u.out_h) { return; }
    let px = min(u32(floor((f32(g.x) + 0.5) * u.sx)), u.src_w - 1u);
    let py = min(u32(floor((f32(g.y) + 0.5) * u.sy)), u.src_h - 1u);
    var acc = vec4<u32>(0u);
    for (var i = 0u; i < u.layers; i++) {
        let p = params[i];
        if (p.visible == 0u || p.op16 == 0u) { continue; }
        let sf = textureLoad(layers, vec2<i32>(i32(px), i32(py)), i32(i), 0);
        let s = vec4<u32>(round(sf * 255.0));
        if (p.mode == 0u) {
            let sa = (s.w * p.op16 + 32767u) / 65535u;
            let inv = 255u - sa;
            let sv = vec4<u32>(s.x, s.y, s.z, 255u);
            let r = vec4<u32>(d255(sv.x * sa), d255(sv.y * sa), d255(sv.z * sa), d255(sv.w * sa))
                  + vec4<u32>(d255(acc.x * inv), d255(acc.y * inv), d255(acc.z * inv), d255(acc.w * inv));
            acc = min(r, vec4<u32>(255u));
        } else {
            let K = 1.0 / 255.0;
            let sa = f32(s.w) * K * (f32(p.op16) / 65535.0);
            let ab = f32(acc.w) * K;
            let inv = 1.0 - sa;
            let cs = vec3<f32>(s.xyz) * K;
            let pp = vec3<f32>(acc.xyz) * K;
            var x = vec3<f32>(0.0);
            switch (p.mode) {
                case 1u: { x = pp * cs; }
                case 2u: { x = pp + cs * ab - pp * cs; }
                case 3u: { x = min(pp, cs * ab); }
                case 4u: { x = max(pp, cs * ab); }
                case 5u: { x = abs(pp - cs * ab); }
                default: {
                    let lo = 2.0 * pp * cs;
                    let hi = vec3<f32>(ab) - 2.0 * (vec3<f32>(ab) - pp) * (vec3<f32>(1.0) - cs);
                    x = select(hi, lo, 2.0 * pp <= vec3<f32>(ab));
                }
            }
            let v = cs * sa * (1.0 - ab) + sa * x + pp * inv;
            let c = vec3<u32>(clamp(v * 255.0 + 0.5, vec3<f32>(0.0), vec3<f32>(255.0)));
            let a = u32(clamp((sa + ab * inv) * 255.0 + 0.5, 0.0, 255.0));
            acc = vec4<u32>(c, a);
        }
    }
    textureStore(out_tex, vec2<i32>(g.xy), vec4<f32>(acc) / 255.0);
}
"#;

fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = Box::pin(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

fn arg_wh(args: &[String], name: &str, d: (u32, u32)) -> (u32, u32) {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.split_once('x'))
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .unwrap_or(d)
}

fn arg_n(args: &[String], name: &str, d: usize) -> usize {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(d)
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

#[derive(Clone, Copy)]
struct LayerSpec {
    /// 引擎 Fill 的 u8(直接當預乘值存放)。
    rgba: [u8; 4],
    multiply: bool,
    opacity: f32,
    visible: bool,
}

fn specs(n: usize) -> Vec<LayerSpec> {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    (0..n)
        .map(|i| {
            if i == 0 {
                LayerSpec { rgba: [q(0.9), q(0.9), q(0.9), 255], multiply: false, opacity: 1.0, visible: true }
            } else {
                let f = i as f32 / n as f32;
                LayerSpec { rgba: [q(f), q(1.0 - f), q(0.5), q(0.4)], multiply: i % 3 == 0, opacity: 1.0, visible: true }
            }
        })
        .collect()
}

fn layer_pixels(spec: &LayerSpec, w: u32, h: u32, noise: Option<u32>) -> Vec<u8> {
    let mut v = vec![0u8; (w * h * 4) as usize];
    match noise {
        None => {
            for p in v.chunks_exact_mut(4) {
                p.copy_from_slice(&spec.rgba);
            }
        }
        Some(seed) => {
            for (i, p) in v.chunks_exact_mut(4).enumerate() {
                let hsh = (i as u32).wrapping_mul(2654435761).wrapping_add(seed.wrapping_mul(40503)) >> 27; // 0..31
                for c in 0..4 {
                    p[c] = spec.rgba[c].saturating_sub(hsh as u8);
                }
            }
        }
    }
    v
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

impl Gpu {
    fn wait(&self) {
        self.device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
    }
}

fn init_gpu() -> (Gpu, String) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .expect("adapter");
    let info = adapter.get_info();
    let desc = format!("{} ({:?})", info.name, info.backend);
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("composite"),
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("device");
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("composite"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty, count: None };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            entry(
                0,
                wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            ),
            entry(
                1,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
            entry(
                2,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
            ),
            entry(
                3,
                wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
            ),
        ],
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("composite"),
        layout: Some(&pl),
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    (Gpu { device, queue, pipeline, layout }, desc)
}

/// 一個輸出大小固定的合成目標。
struct Target {
    w: u32,
    h: u32,
    out: wgpu::Texture,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

fn make_target(
    g: &Gpu,
    (w, h): (u32, u32),
    src: (u32, u32),
    layers: u32,
    params: &wgpu::Buffer,
    layer_view: &wgpu::TextureView,
) -> Target {
    let out = g.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("out"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let uniform = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("u"),
        size: 32,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let (sx, sy) = (src.0 as f32 / w as f32, src.1 as f32 / h as f32);
    let mut u = Vec::new();
    for v in [w, h, layers, src.0, src.1] {
        u.extend_from_slice(&v.to_le_bytes());
    }
    for v in [sx, sy] {
        u.extend_from_slice(&v.to_le_bytes());
    }
    u.extend_from_slice(&0u32.to_le_bytes());
    g.queue.write_buffer(&uniform, 0, &u);
    let out_view = out.create_view(&Default::default());
    let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &g.layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: params.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(layer_view) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&out_view) },
        ],
    });
    Target { w, h, out, uniform, bind }
}

fn dispatch(g: &Gpu, t: &Target, enc: &mut wgpu::CommandEncoder) {
    let _ = &t.uniform;
    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
    pass.set_pipeline(&g.pipeline);
    pass.set_bind_group(0, &t.bind, &[]);
    pass.dispatch_workgroups(t.w.div_ceil(16), t.h.div_ceil(8), 1);
}

fn params_bytes(specs: &[LayerSpec]) -> Vec<u8> {
    let mut v = Vec::new();
    for s in specs {
        let op16 = (s.opacity.clamp(0.0, 1.0) * 65535.0 + 0.5) as u32;
        let mode = if s.multiply { 1u32 } else { 0 };
        for x in [op16, mode, s.visible as u32, 0] {
            v.extend_from_slice(&x.to_le_bytes());
        }
    }
    v
}

/// 合成一次並等到完成;回傳牆鐘毫秒。
fn composite_once(g: &Gpu, t: &Target) -> f64 {
    let start = Instant::now();
    let mut enc = g.device.create_command_encoder(&Default::default());
    dispatch(g, t, &mut enc);
    g.queue.submit([enc.finish()]);
    g.wait();
    start.elapsed().as_secs_f64() * 1e3
}

fn readback(g: &Gpu, t: &Target) -> (Vec<u8>, f64) {
    let start = Instant::now();
    let bpr = (t.w * 4).div_ceil(256) * 256;
    let buf = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (bpr * t.h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = g.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        t.out.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bpr), rows_per_image: Some(t.h) },
        },
        wgpu::Extent3d { width: t.w, height: t.h, depth_or_array_layers: 1 },
    );
    g.queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    g.wait();
    let data = buf.slice(..).get_mapped_range().expect("mapped range");
    let mut out = Vec::with_capacity((t.w * t.h * 4) as usize);
    for row in 0..t.h {
        let s = (row * bpr) as usize;
        out.extend_from_slice(&data[s..s + (t.w * 4) as usize]);
    }
    drop(data);
    (out, start.elapsed().as_secs_f64() * 1e3)
}

fn engine_frame(specs_: &[LayerSpec], (w, h): (u32, u32)) -> (Vec<u8>, f64) {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w, h },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(Rgba { r: 0.9, g: 0.9, b: 0.9, a: 1.0 }),
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
        })
        .expect("doc")
        .created_docs[0];
    let n = specs_.len();
    for (i, s) in specs_.iter().enumerate().skip(1) {
        let id = e
            .execute(Command::AddLayer { doc, name: format!("L{i}"), kind: LayerKind::Raster, at: LayerPosition::Top })
            .expect("layer")
            .created_layers[0];
        let f = i as f32 / n as f32;
        e.execute(Command::Fill { doc, layer: id, color: Rgba { r: f, g: 1.0 - f, b: 0.5, a: 0.4 } }).expect("fill");
        if s.multiply {
            let patch = LayerPatch { blend: Some(BlendMode::Multiply), ..Default::default() };
            e.execute(Command::SetLayer { doc, layer: id, patch }).expect("blend");
        }
    }
    let start = Instant::now();
    let batch = e
        .render_tiles(
            &RenderRequest {
                doc,
                level: 0,
                region: Rect::new(0, 0, w, h),
                output: ColorSpace::SRGB,
                format: DisplayFormat::Bgra8,
                prefer_gpu: false,
                include_pending: false,
            },
            &[],
        )
        .expect("render");
    let ms = start.elapsed().as_secs_f64() * 1e3;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for t in &batch.tiles {
        let TilePixels::Cpu(d) = &t.pixels else { panic!("cpu pixels") };
        let (x0, y0) = (t.key.tx * t.tile_size, t.key.ty * t.tile_size);
        for row in 0..t.height {
            for x in 0..t.width {
                let s = ((row * t.width + x) * 4) as usize;
                let o = (((y0 + row) * w + x0 + x) * 4) as usize;
                rgba[o..o + 4].copy_from_slice(&[d[s + 2], d[s + 1], d[s], d[s + 3]]); // BGRA → RGBA
            }
        }
    }
    (rgba, ms)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (w, h) = arg_wh(&args, "--size", (6000, 4000));
    let (vw, vh) = arg_wh(&args, "--view", (3840, 2160));
    let n = arg_n(&args, "--layers", 10).max(2);
    let repeat = arg_n(&args, "--repeat", 15).max(3);
    let noise = args.iter().any(|a| a == "--noise");
    let compare = !args.iter().any(|a| a == "--no-compare") && !noise;

    let (g, adapter) = init_gpu();
    println!("adapter: {adapter}");
    println!(
        "image {w}x{h}, {n} dense layers (Multiply every 3), view {vw}x{vh}, content: {}, median of {repeat}\n",
        if noise { "per-pixel noise" } else { "solid fills" }
    );

    let mut sp = specs(n);
    let layer_bytes = w as u64 * h as u64 * 4;
    println!("layer data {} MiB ({} layers)", layer_bytes * n as u64 / (1 << 20), n);

    // ---- initial upload ----
    let tex = g.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("layers"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: n as u32 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let t_up = Instant::now();
    let mut gen_ms = 0.0;
    for (i, s) in sp.iter().enumerate() {
        let t = Instant::now();
        let px = layer_pixels(s, w, h, noise.then_some(i as u32));
        gen_ms += t.elapsed().as_secs_f64() * 1e3;
        g.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y: 0, z: i as u32 },
                aspect: wgpu::TextureAspect::All,
            },
            &px,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }
    g.wait();
    let up_total = t_up.elapsed().as_secs_f64() * 1e3;
    let up = up_total - gen_ms;
    println!(
        "initial upload: {:.0} ms for {} MiB ({:.1} GiB/s; excludes {:.0} ms spent generating the pixels on the CPU)\n",
        up,
        layer_bytes * n as u64 / (1 << 20),
        (layer_bytes * n as u64) as f64 / (1u64 << 30) as f64 / (up / 1e3),
        gen_ms
    );

    let params = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("params"),
        size: (n * 16) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let set_params = |sp: &[LayerSpec]| g.queue.write_buffer(&params, 0, &params_bytes(sp));
    set_params(&sp);
    let full = make_target(&g, (w, h), (w, h), n as u32, &params, &view);
    let fit = make_target(&g, (vw, vh), (w, h), n as u32, &params, &view);

    // ---- correctness against the CPU engine (full resolution) ----
    if compare {
        println!("building the CPU reference with the engine ...");
        let (cpu, cpu_ms) = engine_frame(&sp, (w, h));
        composite_once(&g, &full);
        let (gpu, _) = readback(&g, &full);
        let (mut worst, mut over0, mut over1) = (0i32, 0u64, 0u64);
        for (a, b) in cpu.iter().zip(&gpu) {
            let d = (*a as i32 - *b as i32).abs();
            worst = worst.max(d);
            over0 += (d > 0) as u64;
            over1 += (d > 1) as u64;
        }
        println!(
            "GPU vs CPU engine, full resolution: max difference {worst} levels; {:.4}% of bytes differ, {:.4}% by more than 1 (engine cold render {cpu_ms:.0} ms)\n",
            over0 as f64 * 100.0 / cpu.len() as f64,
            over1 as f64 * 100.0 / cpu.len() as f64
        );
    }

    println!("{:<44} {:>10}", "scenario (ms until the GPU is idle)", "median");
    let run = |t: &Target, edit: &mut dyn FnMut(usize)| -> f64 {
        composite_once(&g, t); // warm-up (shader/pipeline caches)
        let mut v: Vec<f64> = (0..repeat)
            .map(|i| {
                edit(i);
                composite_once(&g, t)
            })
            .collect();
        median(&mut v)
    };
    let line = |name: &str, ms: f64| println!("{name:<44} {ms:>10.2}");

    let top = n - 1;
    let mid = n / 2;
    for (label, t) in [("fit view", &fit), ("full resolution", &full)] {
        let toggle = run(t, &mut |i| {
            sp[top].visible = i % 2 == 0;
            set_params(&sp);
        });
        sp[top].visible = true;
        set_params(&sp);
        line(&format!("{label}: toggle top layer"), toggle);
        let opacity = run(t, &mut |i| {
            sp[mid].opacity = 0.3 + 0.05 * (i % 5) as f32;
            set_params(&sp);
        });
        sp[mid].opacity = 1.0;
        set_params(&sp);
        line(&format!("{label}: opacity of middle layer"), opacity);
    }

    // brush stroke: upload one 256x256 storage tile of one layer, then recomposite the view
    let tile = vec![200u8; 256 * 256 * 4];
    let brush = run(&fit, &mut |i| {
        g.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 1024 + (i as u32 % 4) * 256, y: 1024, z: top as u32 },
                aspect: wgpu::TextureAspect::All,
            },
            &tile,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256 * 4), rows_per_image: Some(256) },
            wgpu::Extent3d { width: 256, height: 256, depth_or_array_layers: 1 },
        );
    });
    line("fit view: brush stroke (256x256 upload)", brush);

    // steady-state throughput: several dispatches queued back to back
    composite_once(&g, &fit);
    let k = 20;
    let t = Instant::now();
    let mut enc = g.device.create_command_encoder(&Default::default());
    for _ in 0..k {
        dispatch(&g, &fit, &mut enc);
    }
    g.queue.submit([enc.finish()]);
    g.wait();
    line("fit view: back-to-back throughput (per frame)", t.elapsed().as_secs_f64() * 1e3 / k as f64);

    // readback cost, for front ends that cannot keep the result on the GPU
    let mut v: Vec<f64> = (0..5).map(|_| readback(&g, &fit).1).collect();
    line("fit view: read the result back to the CPU", median(&mut v));
    println!();
    println!("VRAM for the layers: {} MiB; output targets: {} MiB", layer_bytes * n as u64 / (1 << 20), (full.w as u64 * full.h as u64 * 4 + fit.w as u64 * fit.h as u64 * 4) / (1 << 20));
}
