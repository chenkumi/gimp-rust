//! 量同一份濾鏡在原生、WASM(直接寫記憶體)與 WASM 元件(WIT)下的速度。用法:host <simd 目錄> <無 simd 目錄>

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use wasmtime::component::{Component, Linker};
use wasmtime::{Config, Engine, Instance, Memory, Module, Result, Store, TypedFunc};

wasmtime::component::bindgen!({ path: "../wit", world: "filter" });

const SIZE: usize = 4096;
const TILE: usize = 256;

/// 一個執行緒的濾鏡實例:算 `window` 裡的一塊,寫進 `out`。
trait Worker {
    fn run(&mut self, kind: u32, sigma: f32, window: &[f32], job: algo::Job, out: &mut Vec<f32>) -> Result<()>;
}

struct Native;

impl Worker for Native {
    fn run(&mut self, kind: u32, sigma: f32, window: &[f32], job: algo::Job, out: &mut Vec<f32>) -> Result<()> {
        out.resize(job.out_width * job.out_height * 4, 0.0);
        algo::run(kind, sigma, algo::pixels(window), job, out.as_chunks_mut().0);
        Ok(())
    }
}

type RunArgs = (u32, f32, u32, u32, u32, u32, u32, u32);

struct Core {
    store: Store<()>,
    memory: Memory,
    buffers: TypedFunc<(u32, u32), u32>,
    run: TypedFunc<RunArgs, u32>,
}

impl Core {
    fn new(engine: &Engine, module: &Module) -> Result<Self> {
        let mut store = Store::new(engine, ());
        // 開著中斷檢查(外掛逾時與取消需要),期限設得很遠。
        store.set_epoch_deadline(1 << 40);
        let instance = Instance::new(&mut store, module, &[])?;
        let memory = instance.get_memory(&mut store, "memory").expect("memory");
        let buffers = instance.get_typed_func(&mut store, "buffers")?;
        let run = instance.get_typed_func(&mut store, "run")?;
        Ok(Self { store, memory, buffers, run })
    }
}

impl Worker for Core {
    fn run(&mut self, kind: u32, sigma: f32, window: &[f32], job: algo::Job, out: &mut Vec<f32>) -> Result<()> {
        let len = job.out_width * job.out_height * 4;
        let input = self.buffers.call(&mut self.store, (window.len() as u32, len as u32))? as usize;
        self.memory.data_mut(&mut self.store)[input..input + window.len() * 4].copy_from_slice(bytemuck::cast_slice(window));
        let j = [job.width, job.height, job.left, job.top, job.out_width, job.out_height].map(|v| v as u32);
        let at = self.run.call(&mut self.store, (kind, sigma, j[0], j[1], j[2], j[3], j[4], j[5]))? as usize;
        out.resize(len, 0.0);
        bytemuck::cast_slice_mut::<f32, u8>(out).copy_from_slice(&self.memory.data(&self.store)[at..at + len * 4]);
        Ok(())
    }
}

struct Wit {
    store: Store<()>,
    filter: Filter,
}

impl Worker for Wit {
    fn run(&mut self, kind: u32, sigma: f32, window: &[f32], job: algo::Job, out: &mut Vec<f32>) -> Result<()> {
        let j = [job.width, job.height, job.left, job.top, job.out_width, job.out_height].map(|v| v as u32);
        *out = self.filter.call_run(&mut self.store, kind, sigma, window, j[0], j[1], j[2], j[3], j[4], j[5])?;
        Ok(())
    }
}

/// 整張圖跑一次,回傳秒數。分塊由執行緒搶著做;切窗口與寫回的成本各版本相同。
fn pass(workers: &mut [Box<dyn Worker + Send + '_>], kind: u32, sigma: f32, image: &[f32], result: &mut [f32]) -> f64 {
    let margin = algo::margin(kind, sigma);
    let across = SIZE.div_ceil(TILE);
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::new());
    let start = Instant::now();
    std::thread::scope(|scope| {
        for worker in workers.iter_mut() {
            let (next, done) = (&next, &done);
            scope.spawn(move || {
                let (mut window, mut out) = (Vec::new(), Vec::new());
                loop {
                    let n = next.fetch_add(1, Ordering::Relaxed);
                    if n >= across * across {
                        break;
                    }
                    let (x, y) = (n % across * TILE, n / across * TILE);
                    let (x0, y0) = (x.saturating_sub(margin), y.saturating_sub(margin));
                    let (x1, y1) = ((x + TILE + margin).min(SIZE), (y + TILE + margin).min(SIZE));
                    window.clear();
                    for row in y0..y1 {
                        window.extend_from_slice(&image[(row * SIZE + x0) * 4..(row * SIZE + x1) * 4]);
                    }
                    let job = algo::Job { width: x1 - x0, height: y1 - y0, left: x - x0, top: y - y0, out_width: TILE, out_height: TILE };
                    worker.run(kind, sigma, &window, job, &mut out).expect("filter");
                    done.lock().unwrap().push((x, y, out.clone()));
                }
            });
        }
    });
    let seconds = start.elapsed().as_secs_f64();
    for (x, y, tile) in done.into_inner().unwrap() {
        for row in 0..TILE {
            result[((y + row) * SIZE + x) * 4..][..TILE * 4].copy_from_slice(&tile[row * TILE * 4..][..TILE * 4]);
        }
    }
    seconds
}

fn main() -> Result<()> {
    let dirs: Vec<String> = std::env::args().skip(1).collect();
    let mut config = Config::new();
    config.epoch_interruption(true);
    let engine = Engine::new(&config)?;

    let mut modules = Vec::new();
    for dir in &dirs {
        let core = std::fs::read(format!("{dir}/guest_core.wasm"))?;
        let wit = std::fs::read(format!("{dir}/guest_wit.wasm"))?;
        let start = Instant::now();
        let module = Module::new(&engine, &core)?;
        let core_ms = start.elapsed().as_secs_f64() * 1e3;
        let encoded = wit_component::ComponentEncoder::default().validate(true).module(&wit).expect("module").encode().expect("component");
        let start = Instant::now();
        let component = Component::new(&engine, &encoded)?;
        println!("{dir}: core {} KB, compile {core_ms:.0} ms; component {} KB, compile {:.0} ms", core.len() / 1024, encoded.len() / 1024, start.elapsed().as_secs_f64() * 1e3);
        modules.push((module, component));
    }
    let linker = Linker::new(&engine);
    let new_wit = |c: &Component| -> Result<Wit> {
        let mut store = Store::new(&engine, ());
        store.set_epoch_deadline(1 << 40);
        let filter = Filter::instantiate(&mut store, c, &linker)?;
        Ok(Wit { store, filter })
    };
    let start = Instant::now();
    for _ in 0..100 {
        new_wit(&modules[0].1)?;
    }
    println!("instantiate component: {:.0} us", start.elapsed().as_secs_f64() * 1e4);

    let image: Vec<f32> = (0..SIZE * SIZE * 4).map(|i| ((i * 2654435761) % 1000) as f32 / 1000.0).collect();
    let cores = std::thread::available_parallelism()?.get();
    println!("image {SIZE}x{SIZE} rgba-f32, tile {TILE}; best of 3, ms (ratio to native)");
    for threads in [1, cores] {
        for (label, kind, sigma) in [("invert", 0, 0.0), ("blur sigma 2", 1, 2.0), ("blur sigma 8", 1, 8.0)] {
            let mut reference = Vec::new();
            let mut base = 0.0;
            let mut line = format!("{threads:>2} threads  {label:<13}");
            for (name, variant) in [("native", 0), ("core+simd", 1), ("wit+simd", 2), ("core", 3), ("wit", 4)] {
                let mut workers: Vec<Box<dyn Worker + Send>> = Vec::new();
                for _ in 0..threads {
                    workers.push(match variant {
                        0 => Box::new(Native),
                        1 => Box::new(Core::new(&engine, &modules[0].0)?),
                        2 => Box::new(new_wit(&modules[0].1)?),
                        3 => Box::new(Core::new(&engine, &modules[1].0)?),
                        _ => Box::new(new_wit(&modules[1].1)?),
                    });
                }
                let mut result = vec![0.0f32; SIZE * SIZE * 4];
                let ms = (0..3).map(|_| pass(&mut workers, kind, sigma, &image, &mut result) * 1e3).fold(f64::MAX, f64::min);
                if variant == 0 {
                    (base, reference) = (ms, result);
                } else {
                    assert!(result.iter().zip(&reference).all(|(a, b)| (a - b).abs() < 1e-5), "{name} differs from native");
                }
                line += &format!("  {name} {ms:>7.0} ({:.2}x)", ms / base);
            }
            println!("{line}");
        }
    }
    Ok(())
}
