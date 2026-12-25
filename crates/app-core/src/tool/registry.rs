//! The set of tools, in toolbox order (GIMP's registration order).

use std::collections::HashMap;

use super::{Tool, ToolId, ToolInfo};

pub type ToolFactory = Box<dyn Fn() -> Box<dyn Tool> + Send + Sync>;

struct Entry {
    info: ToolInfo,
    factory: ToolFactory,
}

#[derive(Default)]
pub struct ToolRegistry {
    entries: Vec<Entry>,
    index: HashMap<ToolId, usize>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a tool. The id must be new; the order of calls is the toolbox order.
    pub fn register(&mut self, info: ToolInfo, factory: ToolFactory) -> Result<(), String> {
        if self.index.contains_key(&info.id) {
            return Err(format!("tool already registered: {}", info.id.0));
        }
        self.index.insert(info.id.clone(), self.entries.len());
        self.entries.push(Entry { info, factory });
        Ok(())
    }

    /// Replaces the description of a registered tool (its option choices follow a resource list).
    pub fn update_info(&mut self, info: ToolInfo) {
        if let Some(&i) = self.index.get(&info.id) {
            self.entries[i].info = info;
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Registered tools in toolbox order.
    pub fn infos(&self) -> impl Iterator<Item = &ToolInfo> {
        self.entries.iter().map(|e| &e.info)
    }

    pub fn info(&self, id: &ToolId) -> Option<&ToolInfo> {
        self.index.get(id).map(|&i| &self.entries[i].info)
    }

    /// A fresh instance in its initial state.
    pub fn create(&self, id: &ToolId) -> Result<Box<dyn Tool>, String> {
        let i = *self.index.get(id).ok_or_else(|| format!("unknown tool: {}", id.0))?;
        Ok((self.entries[i].factory)())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::*;

    struct Dummy(ToolInfo);

    impl Tool for Dummy {
        fn info(&self) -> &ToolInfo {
            &self.0
        }
        fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
            ToolOutput::none()
        }
        fn pointer(&mut self, _: &PointerEvent, _: &ToolEnv) -> ToolOutput {
            ToolOutput::none()
        }
    }

    fn info(id: &str) -> ToolInfo {
        ToolInfo {
            id: ToolId::new(id),
            label: id.to_string(),
            group: "Test".into(),
            icon: String::new(),
            shortcut: None,
            options: vec![],
            traits: ToolTraits::default(),
        }
    }

    fn register(r: &mut ToolRegistry, id: &str) -> Result<(), String> {
        let i = info(id);
        let i2 = i.clone();
        r.register(i, Box::new(move || Box::new(Dummy(i2.clone()))))
    }

    #[test]
    fn tools_list_in_registration_order() {
        let mut r = ToolRegistry::new();
        for id in ["gimp:b", "gimp:a", "gimp:c"] {
            register(&mut r, id).unwrap();
        }
        let ids: Vec<_> = r.infos().map(|i| i.id.0.clone()).collect();
        assert_eq!(ids, ["gimp:b", "gimp:a", "gimp:c"]);
        assert_eq!(r.len(), 3);
    }

    #[test]
    fn a_duplicate_id_is_refused_and_keeps_the_first() {
        let mut r = ToolRegistry::new();
        register(&mut r, "gimp:a").unwrap();
        let err = register(&mut r, "gimp:a").unwrap_err();
        assert_eq!(err, "tool already registered: gimp:a");
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn create_returns_a_fresh_instance_and_unknown_ids_fail() {
        let mut r = ToolRegistry::new();
        register(&mut r, "gimp:a").unwrap();
        let t = r.create(&ToolId::new("gimp:a")).unwrap();
        assert_eq!(t.info().id, ToolId::new("gimp:a"));
        assert!(!t.busy());
        assert_eq!(r.create(&ToolId::new("gimp:nope")).err().unwrap(), "unknown tool: gimp:nope");
        assert!(r.info(&ToolId::new("gimp:nope")).is_none());
    }

    #[test]
    fn option_defaults_come_from_the_specs() {
        use gimp_engine::extension::{ParamSpec, ParamType};
        use gimp_engine::Value;
        let spec = |name: &str, ty, default| ToolOptionSpec {
            param: ParamSpec { name: name.into(), label: name.into(), ty, default, range: None },
            group: String::new(),
            widget: OptionWidget::Auto,
            scope: OptionScope::PerTool,
            when: vec![],
        };
        let o = ToolOptions::defaults(&[
            spec("threshold", ParamType::Int, Some(Value::Int(15))),
            spec("antialias", ParamType::Bool, Some(Value::Bool(true))),
            spec("unset", ParamType::Float, None),
        ]);
        assert_eq!(o.int("threshold"), Some(15));
        assert_eq!(o.bool("antialias"), Some(true));
        assert_eq!(o.get("unset"), None);
        assert_eq!(o.float("threshold"), Some(15.0));
        assert_eq!(o.bool("threshold"), None);
    }
}
