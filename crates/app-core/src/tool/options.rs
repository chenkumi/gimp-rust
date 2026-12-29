//! Tool options. The engine's [`ParamSpec`] cannot describe an enumeration, so a tool option wraps it with the widget
//! and the scope.

use std::collections::HashMap;

use gimp_engine::extension::{ParamSpec, ParamType};
use gimp_engine::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct OptionChoice {
    pub value: Value,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OptionWidget {
    Auto,
    Slider,
    Checkbox,
    Choice(Vec<OptionChoice>),
    ColorPicker,
    ResourcePicker,
    /// A line of text typed in (the custom dash pattern).
    Text,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionScope {
    /// Foreground / background colour.
    Session,
    /// Kept per tool for the session (default).
    PerTool,
    /// Shared by every tool naming the same key (e.g. brush size across paint tools).
    Shared(String),
    /// Read at `Down` and fixed for the whole interaction.
    Snapshot,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolOptionSpec {
    pub param: ParamSpec,
    pub group: String,
    pub widget: OptionWidget,
    pub scope: OptionScope,
    /// The option bar shows the option only while every `(option, accepted values)` holds (an empty list: always).
    /// The value stays and keeps working while hidden; hiding is about the bar, not the tool.
    pub when: Vec<(String, Vec<Value>)>,
}

impl ToolOptionSpec {
    /// Whether the option bar shows this option for the current values.
    pub fn visible(&self, vals: &ToolOptions) -> bool {
        self.when.iter().all(|(name, accepted)| vals.get(name).is_some_and(|v| accepted.contains(v)))
    }

    /// Checks `value` against the spec and returns the value to store: the type must match, numbers are clamped to the
    /// range, a `Choice` widget only accepts one of its values.
    pub fn coerce(&self, value: &Value) -> Result<Value, String> {
        let name = &self.param.name;
        let bad = || Err(format!("option {name}: wrong type"));
        let v = match (&self.param.ty, value) {
            (ParamType::Bool, Value::Bool(_)) | (ParamType::String, Value::String(_)) | (ParamType::Color, Value::Color(_)) | (ParamType::Rect, Value::Rect(_)) => {
                value.clone()
            }
            (ParamType::Int, Value::Int(i)) => match self.param.range {
                Some((lo, hi)) => Value::Int((*i).clamp(lo as i64, hi as i64)),
                None => value.clone(),
            },
            (ParamType::Float, Value::Float(f)) => match self.param.range {
                Some((lo, hi)) => Value::Float(f.clamp(lo, hi)),
                None => value.clone(),
            },
            (ParamType::Int, Value::Float(f)) => {
                let i = f.round() as i64;
                Value::Int(self.param.range.map_or(i, |(lo, hi)| i.clamp(lo as i64, hi as i64)))
            }
            (ParamType::Float, Value::Int(i)) => {
                let f = *i as f64;
                Value::Float(self.param.range.map_or(f, |(lo, hi)| f.clamp(lo, hi)))
            }
            _ => return bad(),
        };
        if let OptionWidget::Choice(choices) = &self.widget
            && !choices.iter().any(|c| c.value == v)
        {
            return Err(format!("option {name}: not one of the choices"));
        }
        Ok(v)
    }
}

/// Current values, `name -> Value`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolOptions {
    values: HashMap<String, Value>,
}

impl ToolOptions {
    /// Every set option, for saving.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.values.iter()
    }

    /// Every option at its default (options without a default are left unset).
    pub fn defaults(specs: &[ToolOptionSpec]) -> Self {
        let mut o = Self::default();
        for s in specs {
            if let Some(v) = &s.param.default {
                o.values.insert(s.param.name.clone(), preferred(&s.param.name).unwrap_or_else(|| v.clone()));
            }
        }
        o
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.values.get(name)
    }

    pub fn set(&mut self, name: &str, value: Value) {
        self.values.insert(name.to_string(), value);
    }

    pub fn bool(&self, name: &str) -> Option<bool> {
        match self.get(name)? {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn int(&self, name: &str) -> Option<i64> {
        match self.get(name)? {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn float(&self, name: &str) -> Option<f64> {
        match self.get(name)? {
            Value::Float(f) => Some(*f),
            Value::Int(i) => Some(*i as f64),
            _ => None,
        }
    }
}
/// Preferences > Tool Options(GIMP 的 `default-threshold`、`default-interpolation-type`):蓋掉選項原本的預設值。
fn preferred(name: &str) -> Option<Value> {
    match name {
        "threshold" => crate::prefs::get("default-threshold")?.parse().ok().map(Value::Float),
        "interpolation" => crate::prefs::get("default-interpolation").map(Value::String),
        _ => None,
    }
}

