//! Built-in tools.

pub mod bucket_fill;
pub mod color_picker;
pub mod flip_tool;
pub mod magnify;
pub mod move_tool;
pub mod options;
pub mod paint;
pub mod select;
pub mod transform_tool;

use crate::tool::ToolRegistry;

/// Registers the built-in tools in toolbox order (GIMP's order: selection tools first, then the paint tools).
pub fn register_all(reg: &mut ToolRegistry) {
    reg.register(select::rect_select_info(), Box::new(|| Box::new(select::ShapeSelectTool::rect()))).expect("unique id");
    reg.register(select::ellipse_select_info(), Box::new(|| Box::new(select::ShapeSelectTool::ellipse()))).expect("unique id");
    reg.register(select::fuzzy_select_info(), Box::new(|| Box::new(select::FuzzySelectTool::new()))).expect("unique id");
    reg.register(select::by_color_select_info(), Box::new(|| Box::new(select::FuzzySelectTool::by_color()))).expect("unique id");
    reg.register(color_picker::color_picker_info(), Box::new(|| Box::new(color_picker::ColorPickerTool::new()))).expect("unique id");
    reg.register(magnify::magnify_info(), Box::new(|| Box::new(magnify::MagnifyTool::new()))).expect("unique id");
    reg.register(move_tool::move_info(), Box::new(|| Box::new(move_tool::MoveTool::new()))).expect("unique id");
    reg.register(transform_tool::rotate_info(), Box::new(|| Box::new(transform_tool::TransformTool::rotate()))).expect("unique id");
    reg.register(transform_tool::scale_info(), Box::new(|| Box::new(transform_tool::TransformTool::scale()))).expect("unique id");
    reg.register(flip_tool::flip_info(), Box::new(|| Box::new(flip_tool::FlipTool::new()))).expect("unique id");
    reg.register(bucket_fill::bucket_fill_info(), Box::new(|| Box::new(bucket_fill::BucketFillTool::new()))).expect("unique id");
    reg.register(paint::paintbrush_info(), Box::new(|| Box::new(paint::PaintTool::paintbrush()))).expect("unique id");
    reg.register(paint::pencil_info(), Box::new(|| Box::new(paint::PaintTool::pencil()))).expect("unique id");
    reg.register(paint::eraser_info(), Box::new(|| Box::new(paint::PaintTool::eraser()))).expect("unique id");
}
