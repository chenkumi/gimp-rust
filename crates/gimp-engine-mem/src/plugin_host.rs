//! 獨立行程的外掛宿主。協定與限制見 `docs/plugin-host-design.md`。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gimp_engine::extension::{Args, ParamSpec, ParamType, PluginHost, Procedure, ProcedureContext, ProcedureInfo, ProcedureRegistry, ProcedureVersion, ResourceLimits};
use gimp_engine::{EngineError, Point, PixelFormat, Rect, Result, TransferFunction, Value};
use serde_json::{json, Value as Json};

const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
const RUN_TIMEOUT_MS: u64 = 60_000;

/// 已載入的外掛程序。每個文件各有自己的引擎,掃描只做一次。
static LOADED: Mutex<Vec<Arc<dyn Procedure>>> = Mutex::new(Vec::new());

/// 掃描 `dir` 的外掛;之後建立的引擎都認得它們。回傳程序數。
pub fn load_plugins(dir: &Path) -> Result<usize> {
    let found = ProcessHost.discover(dir)?;
    let n = found.len();
    *LOADED.lock().unwrap() = found;
    Ok(n)
}

pub(crate) fn register(registry: &mut ProcedureRegistry) {
    for p in LOADED.lock().unwrap().iter() {
        // 重名的外掛只留第一個。
        let _ = registry.register(p.clone());
    }
}

pub struct ProcessHost;

impl PluginHost for ProcessHost {
    fn name(&self) -> &str {
        "process"
    }

    /// 目錄不存在 = 沒有外掛;回應不合協定的檔案略過。
    fn discover(&self, dir: &Path) -> Result<Vec<Arc<dyn Procedure>>> {
        let Ok(entries) = std::fs::read_dir(dir) else { return Ok(Vec::new()) };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| runnable(p)).collect();
        paths.sort();
        Ok(paths.iter().flat_map(|path| query(path).unwrap_or_default()).collect())
    }
}

fn runnable(path: &Path) -> bool {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if !path.is_file() {
        return false;
    }
    if extension == "py" || (cfg!(windows) && extension == "exe") {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        return path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
    }
    #[allow(unreachable_code)]
    false
}

fn command(path: &Path) -> Command {
    let python = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("py"));
    let mut c = if python { Command::new(if cfg!(windows) { "python" } else { "python3" }) } else { Command::new(path) };
    if python {
        c.arg(path);
    }
    // 圖形介面程式啟動主控台程式時不要彈出視窗。
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    c
}

/// 執行到結束:寫入 `input`,讀回最多 `limit` 位元組;超時或取消就終止。
fn communicate(mut command: Command, input: Vec<u8>, limit: usize, timeout: Duration, cancelled: &dyn Fn() -> bool) -> std::result::Result<Vec<u8>, String> {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let (mut stdin, stdout, stderr) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    // 三條管線同時進行,否則緩衝區滿了會互相卡住。
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let read = |pipe: Box<dyn Read + Send>, limit: u64| {
        std::thread::spawn(move || {
            let (mut pipe, mut out) = (pipe, Vec::new());
            let _ = (&mut pipe).take(limit).read_to_end(&mut out);
            // 超過上限的部分讀掉丟棄。
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
            out
        })
    };
    let (out, err) = (read(Box::new(stdout), limit as u64 + 1), read(Box::new(stderr), 4096));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        let why = if cancelled() {
            "cancelled"
        } else if start.elapsed() > timeout {
            "the plug-in timed out"
        } else {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        let _ = child.kill();
        let _ = child.wait();
        return Err(why.into());
    };
    let _ = writer.join();
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if !status.success() {
        let message = String::from_utf8_lossy(&err);
        return Err(message.lines().rev().find(|l| !l.trim().is_empty()).map_or_else(|| format!("the plug-in failed ({status})"), str::to_owned));
    }
    Ok(out)
}

fn query(path: &Path) -> Option<Vec<Arc<dyn Procedure>>> {
    let mut c = command(path);
    c.arg("--query");
    let out = communicate(c, Vec::new(), 1 << 20, QUERY_TIMEOUT, &|| false).ok()?;
    let json: Json = serde_json::from_slice(&out).ok()?;
    let found = json["procedures"].as_array()?.iter().filter_map(|p| {
        let name = p["name"].as_str()?;
        let params = p["params"].as_array().map(Vec::as_slice).unwrap_or_default().iter().map(param).collect::<Option<Vec<_>>>()?;
        let info = ProcedureInfo {
            name: format!("plugin:{name}"),
            version: ProcedureVersion { major: 1, minor: 0 },
            label: p["label"].as_str().unwrap_or(name).to_owned(),
            menu_path: vec!["Filters".into(), "Plug-ins".into()],
            params,
            needs_layer: true,
            effect_capable: false,
            limits: ResourceLimits { max_memory_mib: None, timeout_ms: Some(RUN_TIMEOUT_MS) },
        };
        Some(Arc::new(ProcessProcedure { path: path.to_owned(), name: name.to_owned(), info }) as Arc<dyn Procedure>)
    });
    Some(found.collect())
}

fn param(p: &Json) -> Option<ParamSpec> {
    let name = p["name"].as_str()?;
    let default = &p["default"];
    let (ty, default) = match p["type"].as_str()? {
        "float" => (ParamType::Float, Value::Float(default.as_f64().unwrap_or(0.0))),
        "int" => (ParamType::Int, Value::Int(default.as_i64().unwrap_or(0))),
        "bool" => (ParamType::Bool, Value::Bool(default.as_bool().unwrap_or(false))),
        "string" => (ParamType::String, Value::String(default.as_str().unwrap_or("").to_owned())),
        _ => return None,
    };
    let range = p["range"].as_array().and_then(|r| Some((r.first()?.as_f64()?, r.get(1)?.as_f64()?)));
    Some(ParamSpec { name: name.to_owned(), label: p["label"].as_str().unwrap_or(name).to_owned(), ty, default: Some(default), range })
}

struct ProcessProcedure {
    path: PathBuf,
    name: String,
    info: ProcedureInfo,
}

impl Procedure for ProcessProcedure {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let failed = |message: String| EngineError::Plugin { procedure: self.info.name.clone(), message };
        let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
        let bounds = cx.image.layer_rect(layer)?;
        let area = cx.region.map_or(bounds, |r| crate::apply::intersect(r, bounds));
        if area.w == 0 || area.h == 0 {
            return Ok(Vec::new());
        }
        let mut pixels = cx.image.read_region(layer, Rect::new(area.x, area.y, area.w, area.h))?;
        let (format, float) = match pixels.format {
            PixelFormat::RGBA8 => ("rgba8", false),
            PixelFormat::RGBA16 => ("rgba16", false),
            _ => ("rgba-f32", true),
        };
        // 浮點圖層永遠存線性值。
        let linear = float || cx.image.layer_color_space(layer)?.transfer == TransferFunction::Linear;
        // 沒給的參數用預設值,外掛收到的一定是完整的。
        let mut values = serde_json::Map::new();
        for p in &self.info.params {
            let value = match args.get(&p.name).or(p.default.as_ref()) {
                Some(Value::Float(v)) => json!(v),
                Some(Value::Int(v)) => json!(v),
                Some(Value::Bool(v)) => json!(v),
                Some(Value::String(v)) => json!(v),
                _ => Json::Null,
            };
            values.insert(p.name.clone(), value);
        }
        let header = json!({ "args": values, "width": area.w, "height": area.h, "format": format, "linear": linear });
        let mut input = format!("{header}\n").into_bytes();
        input.extend_from_slice(&pixels.data);
        let mut c = command(&self.path);
        c.arg("--run").arg(&self.name);
        let timeout = Duration::from_millis(self.info.limits.timeout_ms.unwrap_or(RUN_TIMEOUT_MS));
        let out = communicate(c, input, pixels.data.len(), timeout, &|| (cx.is_cancelled)()).map_err(|m| if (cx.is_cancelled)() { EngineError::Cancelled } else { failed(m) })?;
        if out.len() != pixels.data.len() {
            return Err(failed("the plug-in returned the wrong number of bytes".into()));
        }
        pixels.data = out;
        cx.image.write_region(layer, Point { x: area.x, y: area.y }, &pixels)?;
        Ok(Vec::new())
    }
}
