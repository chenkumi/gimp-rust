//! WASM 濾鏡外掛的宿主(介面見 `plugins/wit/filter.wit`)。分塊、色彩空間、取消與進度和內建的鄰域濾鏡共用。
//!
//! 外掛沒有任何 import,只碰得到傳給它的像素與參數;每次呼叫限制記憶體與時間。

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use gimp_engine::Rgba;
use wasmtime::component::{Component, Linker};
use wasmtime::{Config, Store, StoreLimits, StoreLimitsBuilder};

use super::*;

wasmtime::component::bindgen!({ path: "../../plugins/wit", world: "filter" });
/// 一次呼叫可用的記憶體。
const MEMORY: usize = 1 << 30;
/// 時間限制的刻度;算一個分塊最多 60 秒,查詢類最多 5 秒。
const TICK: std::time::Duration = std::time::Duration::from_millis(100);
const RUN_TICKS: u64 = 600;
const QUERY_TICKS: u64 = 50;

fn engine() -> &'static wasmtime::Engine {
    static ENGINE: OnceLock<wasmtime::Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut config = Config::new();
        config.epoch_interruption(true);
        let engine = wasmtime::Engine::new(&config).expect("wasm engine");
        let ticker = engine.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(TICK);
            ticker.increment_epoch();
        });
        engine
    })
}

fn failed(e: impl std::fmt::Display) -> EngineError {
    EngineError::NotAllowed(format!("the plug-in failed: {e:#}"))
}

/// 已編譯的外掛;每次呼叫開新的實例,分塊之間不共用狀態,可以平行。
struct Module {
    component: Component,
}

impl Module {
    fn call<T>(&self, ticks: u64, f: impl FnOnce(&Filter, &mut Store<StoreLimits>) -> wasmtime::Result<T>) -> Result<T> {
        let mut store = Store::new(engine(), StoreLimitsBuilder::new().memory_size(MEMORY).build());
        store.limiter(|limits| limits);
        store.set_epoch_deadline(ticks);
        let plugin = Filter::instantiate(&mut store, &self.component, &Linker::new(engine())).map_err(failed)?;
        // 只取原因,不把整串 wasm 呼叫堆疊丟給使用者。
        f(&plugin, &mut store).map_err(|e| failed(e.root_cause()))
    }
}

struct WasmFilter {
    id: String,
    info: ProcedureInfo,
    module: Arc<Module>,
    linear: bool,
    pointwise: bool,
}

/// 介面傳不了的值(圖層、矩形…)略過,外掛用自己的預設。
fn wire(args: &Args) -> Vec<Arg> {
    args.iter()
        .filter_map(|(name, value)| {
            let value = match value {
                gimp_engine::Value::Bool(v) => Value::Flag(*v),
                gimp_engine::Value::Int(v) => Value::Integer(*v),
                gimp_engine::Value::Float(v) => Value::Number(*v),
                gimp_engine::Value::String(v) => Value::Text(v.clone()),
                gimp_engine::Value::Color(c) => Value::Color((c.r, c.g, c.b, c.a)),
                _ => return None,
            };
            Some(Arg { name: name.clone(), value })
        })
        .collect()
}

impl WasmFilter {
    fn margin_of(&self, args: &Args) -> Result<u32> {
        self.module.call(QUERY_TICKS, |p, s| p.call_margin(s, &wire(args))).map(|m| m.min(WHOLE_LAYER))
    }
}

impl Procedure for WasmFilter {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn plugin_id(&self) -> Option<&str> {
        Some(&self.id)
    }

    fn pointwise(&self) -> bool {
        self.pointwise
    }

    fn output_growth(&self, args: &Args) -> [u32; 4] {
        // 回「整個圖層」那麼大的值表示不往外長(SDK 的預設值就是 `margin`)。
        let side = |v: u32| if v < WHOLE_LAYER { v } else { 0 };
        self.module.call(QUERY_TICKS, |p, s| p.call_output_growth(s, &wire(args))).map_or([0; 4], |(l, t, r, b)| [l, t, r, b].map(side))
    }

    fn required_input_region(&self, output: Rect, args: &Args) -> Rect {
        output.inflate(self.margin_of(args).unwrap_or(0))
    }

    fn tile_margin(&self, args: &Args) -> Option<u32> {
        Some(self.margin_of(args).unwrap_or(0))
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<gimp_engine::Value>> {
        let margin = self.margin_of(args)?;
        // 取代內建模糊的外掛:`perceptual` 由宿主換運算空間,外掛只要收下參數。
        let space = if self.linear && !crate::args::perceptual(args) { Space::Linear } else { Space::NonLinear };
        // 分塊運算不能回傳錯誤:記下第一個,之後的分塊不再呼叫外掛,整個命令回錯誤(交易回復)。
        let error: Arc<Mutex<Option<EngineError>>> = Arc::default();
        let (module, args, first) = (self.module.clone(), wire(args), error.clone());
        let f: TileFn = Box::new(move |win, out| {
            let len = out.w as usize * out.h as usize;
            let empty = vec![[0.0; 4]; len];
            if first.lock().unwrap().is_some() {
                return empty;
            }
            let job = Job { width: win.rect.w, height: win.rect.h, left: (out.x - win.rect.x) as u32, top: (out.y - win.rect.y) as u32, out_width: out.w, out_height: out.h };
            let result = module.call(RUN_TICKS, |p, s| p.call_run(s, &args, win.px.as_flattened(), job)).and_then(|px| {
                if px.len() != len * 4 {
                    return Err(failed(format!("expected {} values, got {}", len * 4, px.len())));
                }
                Ok(px.as_chunks().0.to_vec())
            });
            result.unwrap_or_else(|e| {
                first.lock().unwrap().get_or_insert(e);
                empty
            })
        });
        let result = run_tiles(cx, &self.info, space, |out| out.inflate(margin), f)?;
        match error.lock().unwrap().take() {
            Some(e) => Err(e),
            None => Ok(result),
        }
    }
}

pub(crate) struct Plugin {
    pub id: String,
    pub label: String,
    /// 替換內建程序;否則是新濾鏡。
    pub replaces: Option<String>,
    pub procedure: Arc<dyn Procedure>,
}

/// 目錄裡的 `.wasm` 與安裝好的套件(`<id>/filter.wasm`),依路徑排序;載不起來的印出原因後略過。
pub(crate) fn discover(dir: &Path) -> Vec<Plugin> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut paths: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .map(|p| if p.is_dir() { p.join(crate::plugin_package::WASM) } else { p })
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wasm")))
        .collect();
    paths.sort();
    paths
        .iter()
        .filter_map(|path| load(path).map_err(|e| eprintln!("cannot load the plug-in {}: {e}", path.display())).ok())
        .collect()
}

fn load(path: &Path) -> Result<Plugin> {
    from_bytes(std::fs::read(path).map_err(failed)?)
}

pub(crate) fn from_bytes(bytes: Vec<u8>) -> Result<Plugin> {
    // `cargo build --target wasm32-unknown-unknown` 產生的是核心模組(型別資訊在自訂區段),要先包成元件。
    let bytes = match wit_component::ComponentEncoder::default().validate(true).module(&bytes) {
        Ok(encoder) => encoder.encode().map_err(failed)?,
        Err(_) => bytes,
    };
    let module = Arc::new(Module { component: Component::new(engine(), &bytes).map_err(failed)? });
    let info = module.call(QUERY_TICKS, |p, s| p.call_describe(s))?;
    describe(module, info)
}

fn describe(module: Arc<Module>, info: Info) -> Result<Plugin> {
    if info.id.is_empty() || info.id == gimp_engine::extension::BUILTIN {
        return Err(failed("the plug-in has no usable id"));
    }
    let params = info.params.into_iter().map(|p| {
        let (ty, default) = match p.default {
            Value::Flag(v) => (ParamType::Bool, gimp_engine::Value::Bool(v)),
            Value::Integer(v) => (ParamType::Int, gimp_engine::Value::Int(v)),
            Value::Number(v) => (ParamType::Float, gimp_engine::Value::Float(v)),
            Value::Text(v) => (ParamType::String, gimp_engine::Value::String(v)),
            Value::Color((r, g, b, a)) => (ParamType::Color, gimp_engine::Value::Color(Rgba { r, g, b, a })),
        };
        ParamSpec { name: p.name, label: p.label, ty, default: Some(default), range: p.range }
    });
    let version = ProcedureVersion { major: info.version_major as _, minor: info.version_minor as _ };
    let procedure = match &info.replaces {
        // 替換品沿用內建的名稱、選單位置與用途,換的只有實作。
        Some(name) => {
            let builtin = crate::procs::builtin_registry();
            let original = builtin.get(name).ok_or_else(|| failed(format!("there is no built-in filter \"{name}\"")))?.info().clone();
            ProcedureInfo { version, params: params.collect(), ..original }
        }
        None => ProcedureInfo {
            // `plugin:` 開頭的名稱會列在 Filters > Plug-ins。
            name: format!("plugin:{}", info.id),
            version,
            menu_path: vec!["Filters".into(), info.label.clone()],
            label: info.label.clone(),
            params: params.collect(),
            needs_layer: true,
            effect_capable: true,
            limits: ResourceLimits::default(),
        },
    };
    let filter = WasmFilter { id: info.id.clone(), info: procedure, module, linear: info.linear, pointwise: info.pointwise };
    Ok(Plugin { id: info.id, label: info.label, replaces: info.replaces, procedure: Arc::new(filter) })
}
