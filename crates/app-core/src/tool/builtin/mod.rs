//! Built-in tools.

pub mod options;
pub mod paint;
pub mod select;

use crate::tool::ToolRegistry;

/// Registers the built-in tools in toolbox order (GIMP's order: selection tools first, then the paint tools).
pub fn register_all(reg: &mut ToolRegistry) {
    reg.register(select::rect_select_info(), Box::new(|| Box::new(select::ShapeSelectTool::rect()))).expect("unique id");
    reg.register(select::ellipse_select_info(), Box::new(|| Box::new(select::ShapeSelectTool::ellipse()))).expect("unique id");
    reg.register(select::fuzzy_select_info(), Box::new(|| Box::new(select::FuzzySelectTool::new()))).expect("unique id");
    reg.register(paint::paintbrush_info(), Box::new(|| Box::new(paint::PaintTool::paintbrush()))).expect("unique id");
    reg.register(paint::eraser_info(), Box::new(|| Box::new(paint::PaintTool::eraser()))).expect("unique id");
}
