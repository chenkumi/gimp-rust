//! 獨立行程的外掛宿主。協定與限制見 `docs/plugin-host-design.md`。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{channel, sync_channel, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gimp_engine::extension::{Args, ParamSpec, ParamType, PluginHost, Procedure, ProcedureContext, ProcedureInfo, ProcedureRegistry, ProcedureVersion, ResourceLimits};
use gimp_engine::{EngineError, LayerId, PixelFormat, Point, ProcedureCall, Rect, Result, TransferFunction, Value};
use serde_json::{json, Value as Json};

const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
const RUN_TIMEOUT_MS: u64 = 60_000;
/// 外掛行程(含它開的子行程)的記憶體上限;外掛可以在查詢回應用 `max_memory_mib` 另外指定。
const MEMORY_MIB: u64 = 4096;

/// 已載入的外掛程序。每個文件各有自己的引擎,掃描只做一次。
static LOADED: Mutex<Vec<Arc<dyn Procedure>>> = Mutex::new(Vec::new());

/// 掃描 `dir` 的外掛;之後建立的引擎都認得它們。回傳程序數。
pub fn load_plugins(dir: &Path) -> Result<usize> {
    #[allow(unused_mut)]
    let mut found = ProcessHost.discover(dir)?;
    #[allow(unused_mut)]
    let mut replacing = 0;
    #[cfg(feature = "wasm")]
    for plugin in crate::nbhd::wasm::discover(dir) {
        if plugin.replaces.is_some() {
            match register_implementation(&plugin.id, plugin.procedure) {
                Ok(()) => replacing += 1,
                Err(e) => eprintln!("cannot load the plug-in \"{}\": {e}", plugin.id),
            }
        } else {
            found.push(plugin.procedure);
        }
    }
    let n = found.len() + replacing;
    *LOADED.lock().unwrap() = found;
    Ok(n)
}

/// 內建濾鏡的替換實作,與使用者對各名稱選用的代號。
static REPLACEMENTS: Mutex<Vec<(String, Arc<dyn Procedure>)>> = Mutex::new(Vec::new());
static CHOICES: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// 登記一個內建程序的替換實作(`id` 是它的代號);之後建立的引擎都認得它,選用了才會生效。
/// 名稱或參數和內建的對不上時回錯誤。
pub fn register_implementation(id: &str, procedure: Arc<dyn Procedure>) -> Result<()> {
    crate::procs::builtin_registry().add_implementation(id, procedure.clone())?;
    let mut list = REPLACEMENTS.lock().unwrap();
    let name = &procedure.info().name;
    list.retain(|(other, p)| other != id || p.info().name != *name);
    list.push((id.to_owned(), procedure));
    Ok(())
}

/// 選用哪些實作(程序名稱 → 代號);沒列的、和代號不存在的用內建。只影響之後建立的引擎。
pub fn choose_implementations(choices: BTreeMap<String, String>) {
    *CHOICES.lock().unwrap() = choices;
}

pub(crate) fn register(registry: &mut ProcedureRegistry) {
    for p in LOADED.lock().unwrap().iter() {
        // 重名的外掛只留第一個。
        let _ = registry.register(p.clone());
    }
    for (id, p) in REPLACEMENTS.lock().unwrap().iter() {
        // 登記時檢查過了。
        let _ = registry.add_implementation(id, p.clone());
    }
    for (name, id) in CHOICES.lock().unwrap().iter() {
        // 外掛被移除了就退回內建。
        let _ = registry.select(name, id);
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

/// 啟動外掛,三條管線都接出來;`memory_mib` 是行程(含子行程)的記憶體上限。回傳的 `Job` 要活到行程結束。
fn spawn(mut command: Command, memory_mib: Option<u64>) -> std::result::Result<(Child, Option<memory::Job>), String> {
    let child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let job = memory_mib.and_then(|mib| memory::Job::limit(&child, mib));
    Ok((child, job))
}

/// 超時或取消的原因。
fn stopped(start: Instant, timeout: Duration, cancelled: &dyn Fn() -> bool) -> Option<&'static str> {
    if cancelled() {
        Some("cancelled")
    } else if start.elapsed() > timeout {
        Some("the plug-in timed out")
    } else {
        None
    }
}

/// 結束碼非 0 時,stderr 的最後一行是錯誤訊息。
fn finished(status: ExitStatus, stderr: &[u8]) -> std::result::Result<(), String> {
    if status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(stderr);
    Err(message.lines().rev().find(|l| !l.trim().is_empty()).map_or_else(|| format!("the plug-in failed ({status})"), str::to_owned))
}

/// 在背景讀到結束,只留前 `limit` 位元組。
fn drain(pipe: impl Read + Send + 'static, limit: u64) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let (mut pipe, mut out) = (pipe, Vec::new());
        let _ = (&mut pipe).take(limit).read_to_end(&mut out);
        // 超過上限的部分讀掉丟棄。
        let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        out
    })
}

/// 執行到結束:寫入 `input`,讀回最多 `limit` 位元組;超時或取消就終止。
fn communicate(command: Command, input: Vec<u8>, limit: usize, memory_mib: Option<u64>, timeout: Duration, cancelled: &dyn Fn() -> bool) -> std::result::Result<Vec<u8>, String> {
    let (mut child, _job) = spawn(command, memory_mib)?;
    let (mut stdin, stdout, stderr) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    // 三條管線同時進行,否則緩衝區滿了會互相卡住。
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let (out, err) = (drain(stdout, limit as u64 + 1), drain(stderr, 4096));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        let Some(why) = stopped(start, timeout, cancelled) else {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        let _ = child.kill();
        let _ = child.wait();
        return Err(why.into());
    };
    let _ = writer.join();
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    finished(status, &err)?;
    Ok(out)
}

/// 逐行訊息協定:送出 `header`,之後外掛每行一個 JSON(帶 `bytes` 的後面接那麼多位元組),`serve` 回覆要送回的
/// 內容(`None` = 不回)。外掛結束就結束。`limit` 是一則訊息能帶的位元組上限。
fn converse(
    command: Command,
    header: Vec<u8>,
    limit: usize,
    memory_mib: Option<u64>,
    timeout: Duration,
    cancelled: &dyn Fn() -> bool,
    serve: &mut dyn FnMut(Json, Vec<u8>) -> Option<Vec<u8>>,
) -> std::result::Result<(), String> {
    let (mut child, _job) = spawn(command, memory_mib)?;
    let (mut stdin, stdout, stderr) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let err = drain(stderr, 4096);
    let (replies, outgoing) = channel::<Vec<u8>>();
    let _ = replies.send(header);
    let writer = std::thread::spawn(move || {
        for bytes in outgoing {
            if stdin.write_all(&bytes).and_then(|()| stdin.flush()).is_err() {
                break;
            }
        }
    });
    // 一次只收一則,外掛送得再快也不會堆在記憶體裡。
    let (incoming, messages) = sync_channel::<std::result::Result<(Json, Vec<u8>), String>>(1);
    std::thread::spawn(move || {
        let mut pipe = BufReader::new(stdout);
        loop {
            let mut line = Vec::new();
            if (&mut pipe).take(1 << 16).read_until(b'\n', &mut line).unwrap_or(0) == 0 {
                break;
            }
            let message = serde_json::from_slice::<Json>(&line).map_err(|_| "the plug-in sent an invalid message".to_owned()).and_then(|json| {
                let n = json["bytes"].as_u64().unwrap_or(0);
                if n > limit as u64 {
                    return Err("the plug-in sent too much data".to_owned());
                }
                let mut data = vec![0; n as usize];
                pipe.read_exact(&mut data).map_err(|_| "the plug-in stopped in the middle of a message".to_owned())?;
                Ok((json, data))
            });
            let failed = message.is_err();
            if incoming.send(message).is_err() || failed {
                break;
            }
        }
    });
    let start = Instant::now();
    let failed = loop {
        if let Some(why) = stopped(start, timeout, cancelled) {
            break Some(why.to_owned());
        }
        match messages.recv_timeout(Duration::from_millis(20)) {
            Ok(Ok((json, data))) => {
                if let Some(reply) = serve(json, data) {
                    let _ = replies.send(reply);
                }
            }
            Ok(Err(why)) => break Some(why),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break None,
        }
    };
    drop(replies);
    if let Some(why) = failed {
        let _ = child.kill();
        let _ = child.wait();
        return Err(why);
    }
    // stdout 關了不代表行程結束了。
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if let Some(why) = stopped(start, timeout, cancelled) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(why.into());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let _ = writer.join();
    finished(status, &err.join().unwrap_or_default())
}

#[cfg(windows)]
mod memory {
    //! Windows Job Object:限制外掛行程與它子行程的記憶體總量;`Job` 丟掉時一併結束還在的子行程。
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    #[derive(Default)]
    struct Limits {
        per_process_user_time: i64,
        per_job_user_time: i64,
        flags: u32,
        minimum_working_set: usize,
        maximum_working_set: usize,
        active_processes: u32,
        affinity: usize,
        priority: u32,
        scheduling: u32,
        io: [u64; 6],
        process_memory: usize,
        job_memory: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }

    const JOB_MEMORY: u32 = 0x200;
    const KILL_ON_CLOSE: u32 = 0x2000;
    const EXTENDED_LIMIT_INFORMATION: i32 = 9;

    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(job: *mut c_void, class: i32, information: *const c_void, length: u32) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    pub struct Job(*mut c_void);

    impl Job {
        /// 設不了就回傳 `None`,外掛照常執行。
        pub fn limit(child: &std::process::Child, mib: u64) -> Option<Job> {
            let bytes = usize::try_from(mib.saturating_mul(1 << 20)).unwrap_or(usize::MAX);
            let limits = Limits { flags: JOB_MEMORY | KILL_ON_CLOSE, job_memory: bytes, ..Default::default() };
            // SAFETY:傳入的結構和長度符合 `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`,行程代碼在 `child` 活著時有效。
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let job = Job(job);
                let set = SetInformationJobObject(job.0, EXTENDED_LIMIT_INFORMATION, std::ptr::from_ref(&limits).cast(), size_of::<Limits>() as u32);
                (set != 0 && AssignProcessToJobObject(job.0, child.as_raw_handle().cast()) != 0).then_some(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY:代碼由 `CreateJobObjectW` 取得,只關一次。
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(not(windows))]
mod memory {
    //! 其他平台沒有實作記憶體上限。
    pub struct Job;

    impl Job {
        pub fn limit(_child: &std::process::Child, _mib: u64) -> Option<Job> {
            None
        }
    }
}

fn query(path: &Path) -> Option<Vec<Arc<dyn Procedure>>> {
    let mut c = command(path);
    c.arg("--query");
    let out = communicate(c, Vec::new(), 1 << 20, Some(MEMORY_MIB), QUERY_TIMEOUT, &|| false).ok()?;
    let json: Json = serde_json::from_slice(&out).ok()?;
    // 2 = 逐行訊息的協定(讀寫其他圖層、呼叫程序、回報進度),否則是一次送像素、一次收像素。
    let interactive = json["protocol"].as_u64() == Some(2);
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
            limits: ResourceLimits { max_memory_mib: Some(p["max_memory_mib"].as_u64().unwrap_or(MEMORY_MIB)), timeout_ms: Some(RUN_TIMEOUT_MS) },
        };
        Some(Arc::new(ProcessProcedure { path: path.to_owned(), name: name.to_owned(), info, interactive }) as Arc<dyn Procedure>)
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
    interactive: bool,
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
        if self.interactive {
            return self.run_interactive(cx, args, layer, area).map(|()| Vec::new());
        }
        let mut pixels = cx.image.read_region(layer, Rect::new(area.x, area.y, area.w, area.h))?;
        let (format, linear) = encoding(cx, layer, pixels.format)?;
        let header = json!({ "args": self.values(args), "width": area.w, "height": area.h, "format": format, "linear": linear });
        let mut input = format!("{header}\n").into_bytes();
        input.extend_from_slice(&pixels.data);
        let mut c = command(&self.path);
        c.arg("--run").arg(&self.name);
        let timeout = Duration::from_millis(self.info.limits.timeout_ms.unwrap_or(RUN_TIMEOUT_MS));
        let out = communicate(c, input, pixels.data.len(), self.info.limits.max_memory_mib, timeout, &|| (cx.is_cancelled)()).map_err(|m| if (cx.is_cancelled)() { EngineError::Cancelled } else { failed(m) })?;
        if out.len() != pixels.data.len() {
            return Err(failed("the plug-in returned the wrong number of bytes".into()));
        }
        pixels.data = out;
        cx.image.write_region(layer, Point { x: area.x, y: area.y }, &pixels)?;
        Ok(Vec::new())
    }
}

/// 協定裡的像素格式名稱,與像素值是不是線性光(浮點圖層永遠存線性值)。
fn encoding(cx: &ProcedureContext<'_>, layer: LayerId, format: PixelFormat) -> Result<(&'static str, bool)> {
    let (name, float) = match format {
        PixelFormat::RGBA8 => ("rgba8", false),
        PixelFormat::RGBA16 => ("rgba16", false),
        _ => ("rgba-f32", true),
    };
    Ok((name, float || cx.image.layer_color_space(layer)?.transfer == TransferFunction::Linear))
}

impl ProcessProcedure {
    /// 沒給的參數用預設值,外掛收到的一定是完整的。
    fn values(&self, args: &Args) -> serde_json::Map<String, Json> {
        self.info
            .params
            .iter()
            .map(|p| {
                let value = match args.get(&p.name).or(p.default.as_ref()) {
                    Some(Value::Float(v)) => json!(v),
                    Some(Value::Int(v)) => json!(v),
                    Some(Value::Bool(v)) => json!(v),
                    Some(Value::String(v)) => json!(v),
                    _ => Json::Null,
                };
                (p.name.clone(), value)
            })
            .collect()
    }

    fn run_interactive(&self, cx: &mut ProcedureContext<'_>, args: &Args, active: LayerId, area: Rect) -> Result<()> {
        let failed = |message: String| EngineError::Plugin { procedure: self.info.name.clone(), message };
        let format = cx.image.read_region(active, Rect::new(area.x, area.y, 1, 1))?.format;
        let (format, linear) = encoding(cx, active, format)?;
        let header = json!({ "protocol": 2, "args": self.values(args), "layer": active.0, "width": area.w, "height": area.h, "format": format, "linear": linear });
        // 一則訊息最多帶得下最大的圖層。
        let mut limit = 0usize;
        for entry in cx.image.layers()? {
            let r = cx.image.layer_rect(entry.id)?;
            limit = limit.max(r.w as usize * r.h as usize * 16);
        }
        let mut c = command(&self.path);
        c.arg("--run").arg(&self.name);
        let timeout = Duration::from_millis(self.info.limits.timeout_ms.unwrap_or(RUN_TIMEOUT_MS));
        let (cancelled, progress) = (cx.is_cancelled, cx.progress);
        let mut serve = |message: Json, data: Vec<u8>| {
            if message["op"] == "progress" {
                progress(message["fraction"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32, message["message"].as_str().unwrap_or(""));
                return None;
            }
            let (mut reply, payload) = match request(cx, &message, data, active, area) {
                Ok((reply, payload)) => (reply, payload),
                Err(e) => (json!({ "ok": false, "error": e.to_string() }), Vec::new()),
            };
            if reply.get("ok").is_none() {
                reply["ok"] = json!(true);
            }
            let mut out = format!("{reply}\n").into_bytes();
            out.extend_from_slice(&payload);
            Some(out)
        };
        converse(c, format!("{header}\n").into_bytes(), limit, self.info.limits.max_memory_mib, timeout, &|| cancelled(), &mut serve)
            .map_err(|m| if cancelled() { EngineError::Cancelled } else { failed(m) })
    }
}

/// 外掛的一個要求;回傳回覆與它後面接的位元組。`active` 圖層讀寫的範圍是 `area`(選取的外框),其他圖層是整層。
fn request(cx: &mut ProcedureContext<'_>, message: &Json, data: Vec<u8>, active: LayerId, area: Rect) -> Result<(Json, Vec<u8>)> {
    let refused = |what: &str| EngineError::NotAllowed(what.into());
    let entries = cx.image.layers()?;
    let layer = match message["layer"].as_u64() {
        Some(id) => entries.iter().find(|e| e.id.0 == id).ok_or_else(|| refused("there is no such layer"))?,
        None => entries.iter().find(|e| e.id == active).ok_or_else(|| refused("there is no such layer"))?,
    };
    let (id, writable) = (layer.id, layer.writable);
    let rect = if id == active { area } else { cx.image.layer_rect(id)? };
    match message["op"].as_str() {
        Some("layers") => {
            let mut list = Vec::new();
            for e in &entries {
                let (r, at) = (cx.image.layer_rect(e.id)?, cx.image.layer_offset(e.id)?);
                list.push(json!({ "id": e.id.0, "name": e.name, "x": at.x, "y": at.y, "width": r.w, "height": r.h, "active": e.id == active, "writable": e.writable }));
            }
            Ok((json!({ "layers": list }), Vec::new()))
        }
        Some("read") => {
            let pixels = cx.image.read_region(id, rect)?;
            let (format, linear) = encoding(cx, id, pixels.format)?;
            let reply = json!({ "x": rect.x, "y": rect.y, "width": rect.w, "height": rect.h, "format": format, "linear": linear, "bytes": pixels.data.len() });
            Ok((reply, pixels.data))
        }
        Some("write") => {
            if !writable {
                return Err(refused("the layer cannot be changed"));
            }
            let mut pixels = cx.image.read_region(id, rect)?;
            if data.len() != pixels.data.len() {
                return Err(refused("wrong number of bytes"));
            }
            pixels.data = data;
            cx.image.write_region(id, Point { x: rect.x, y: rect.y }, &pixels)?;
            Ok((json!({}), Vec::new()))
        }
        Some("call") => {
            if !writable {
                return Err(refused("the layer cannot be changed"));
            }
            let name = message["procedure"].as_str().ok_or_else(|| refused("a procedure name is required"))?;
            let mut call = ProcedureCall::new(name);
            for (key, v) in message["args"].as_object().into_iter().flatten() {
                let value = match v {
                    Json::Bool(b) => Value::Bool(*b),
                    Json::Number(n) => n.as_i64().map_or_else(|| Value::Float(n.as_f64().unwrap_or(0.0)), Value::Int),
                    Json::String(s) => Value::String(s.clone()),
                    _ => return Err(refused("unsupported argument type")),
                };
                call.args.push((key.clone(), value));
            }
            cx.image.call(id, &call)?;
            Ok((json!({}), Vec::new()))
        }
        _ => Err(refused("unknown request")),
    }
}
