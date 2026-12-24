//! Filters > Generic > GEGL Graph:依序套用一串濾鏡。
//!
//! 語法取自 GEGL `gegl/gegl-serialize.c`(`gegl_create_chain_argv`)的線性子集:`運算 屬性=值 …`,運算沒有
//! 命名空間時是 `gegl:`,`#` 之後到行尾是註解。運算要能對到本引擎已有的濾鏡(`xcf_filters::from_gimp`)。
//! 未對齊:GEGL 的通用運算圖(`[...]` 分支、`id=` / `ref=`、關鍵影格 `{...}`、`rel` 長度)、列舉值的名稱與顏色字串
//! 都不支援,遇到就報錯;有選取範圍時每一步各自依遮罩混合。

use gimp_engine::command::ProcedureCall;
use gimp_engine::extension::{ParamType, ProcedureRegistry};
use gimp_engine::{EngineError, Result, Value};

pub(crate) const NAME: &str = "gimp:gegl-graph";

fn bad(message: String) -> EngineError {
    EngineError::NotAllowed(format!("GEGL graph: {message}"))
}

pub(crate) fn parse(pipeline: &str, registry: &ProcedureRegistry) -> Result<Vec<ProcedureCall>> {
    let tokens = pipeline.lines().flat_map(|l| l.split('#').next().unwrap_or("").split_whitespace());
    let mut steps: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for token in tokens {
        if token.contains(['[', ']', '{', '}']) {
            return Err(bad(format!("\"{token}\" is not supported (only a linear chain)")));
        }
        match token.split_once('=') {
            None => steps.push((if token.contains(':') { token.to_owned() } else { format!("gegl:{token}") }, Vec::new())),
            Some((key, _)) if key == "id" || key == "ref" => return Err(bad(format!("\"{token}\" is not supported (only a linear chain)"))),
            Some((key, value)) => match steps.last_mut() {
                Some((_, props)) => props.push((key.to_owned(), value.to_owned())),
                None => return Err(bad(format!("\"{token}\" has no operation before it"))),
            },
        }
    }
    steps.into_iter().map(|(op, props)| step(&op, props, registry)).collect()
}

fn step(op: &str, props: Vec<(String, String)>, registry: &ProcedureRegistry) -> Result<ProcedureCall> {
    use crate::xcf_filters::Prop;
    let mut typed = Vec::new();
    for (key, text) in &props {
        let prop = match text.as_str() {
            "true" => Prop::Bool(true),
            "false" => Prop::Bool(false),
            _ => Prop::Float(text.parse().map_err(|_| bad(format!("{op}: \"{text}\" is not a number or a boolean")))?),
        };
        typed.push((key.clone(), prop));
    }
    let (name, args) = crate::xcf_filters::from_gimp(op, &typed);
    let proc = registry.get(&name).filter(|_| name != NAME).ok_or_else(|| bad(format!("unknown operation {op}")))?;
    let params = &proc.info().params;
    // 改名過參數的運算(`from_gimp` 的特例)不在這裡檢查;其餘的屬性都要是濾鏡有的參數。
    for (key, _) in &props {
        let renamed = matches!(op, "gegl:color-to-alpha" | "gegl:color-exchange" | "gegl:gaussian-blur" | "gegl:component-extract" | "gegl:value-propagate");
        if !renamed && !params.iter().any(|p| p.name == *key) {
            return Err(bad(format!("{op} has no property \"{key}\"")));
        }
    }
    let args = args
        .into_iter()
        .map(|(key, value)| {
            let value = match (params.iter().find(|p| p.name == key).map(|p| p.ty), value) {
                (Some(ParamType::Int), Value::Float(v)) => Value::Int(v.round() as i64),
                (Some(ParamType::Float), Value::Int(v)) => Value::Float(v as f64),
                (_, v) => v,
            };
            (key, value)
        })
        .collect();
    Ok(ProcedureCall { name, args })
}
