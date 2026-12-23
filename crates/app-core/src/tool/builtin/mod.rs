//! Built-in tools.

pub mod bucket_fill;
pub mod cage_tool;
pub mod clone_tool;
pub mod color_picker;
pub mod crop_tool;
pub mod free_select;
pub mod iscissors;
pub mod gradient;
pub mod flip_tool;
pub mod foreground_tool;
pub mod magnify;
pub mod measure_tool;
pub mod move_tool;
pub mod mypaint_tool;
mod npd;
pub mod npd_tool;
pub mod options;
pub mod paint;
pub mod path_tool;
pub mod seamless_tool;
pub mod select;
pub mod quad_tool;
pub mod transform3d;
pub mod shape_tool;
pub mod text_tool;
pub mod transform_frame;
pub mod transform_tool;
pub mod align_tool;
pub mod retouch_tool;
pub mod warp_tool;

use crate::tool::ToolRegistry;

/// Tools that change one layer's pixels or shape: they refuse to work while several layers are selected.
pub fn needs_single_layer(id: &str) -> bool {
    [
        paint::PAINTBRUSH, paint::PENCIL, paint::AIRBRUSH, paint::INK, paint::ERASER,
        clone_tool::CLONE, clone_tool::HEAL, clone_tool::PERSPECTIVE_CLONE, seamless_tool::SEAMLESS_CLONE, foreground_tool::FOREGROUND_SELECT, npd_tool::NPOINT_DEFORM, cage_tool::CAGE, mypaint_tool::MYPAINT, retouch_tool::SMUDGE, retouch_tool::CONVOLVE, retouch_tool::DODGE_BURN,
        bucket_fill::BUCKET_FILL, gradient::GRADIENT, warp_tool::WARP, shape_tool::SHAPE,
    ]
    .contains(&id)
}

/// Registers the built-in tools in toolbox order (GIMP's order: selection tools first, then the paint tools).
pub fn register_all(reg: &mut ToolRegistry) {
    register_all_with(reg, &Default::default());
}

/// [`register_all`] with the caller's hold on the Clone and Heal sources.
pub fn register_all_with(reg: &mut ToolRegistry, sources: &clone_tool::CloneSources) {
    // Move, Rotate and Scale share one pending transformation while there is a selection.
    let frame = transform_frame::new_shared();
    reg.register(select::rect_select_info(), Box::new(|| Box::new(select::ShapeSelectTool::rect()))).expect("unique id");
    reg.register(select::ellipse_select_info(), Box::new(|| Box::new(select::ShapeSelectTool::ellipse()))).expect("unique id");
    reg.register(free_select::free_select_info(), Box::new(|| Box::new(free_select::FreeSelectTool::new()))).expect("unique id");
    reg.register(select::fuzzy_select_info(), Box::new(|| Box::new(select::FuzzySelectTool::new()))).expect("unique id");
    reg.register(foreground_tool::foreground_info(), Box::new(|| Box::new(foreground_tool::ForegroundTool::new()))).expect("unique id");
    reg.register(select::by_color_select_info(), Box::new(|| Box::new(select::FuzzySelectTool::by_color()))).expect("unique id");
    reg.register(iscissors::iscissors_info(), Box::new(|| Box::new(iscissors::IscissorsTool::new()))).expect("unique id");
    reg.register(path_tool::path_info(), Box::new(|| Box::new(path_tool::PathTool::new()))).expect("unique id");
    reg.register(shape_tool::shape_info(), Box::new(|| Box::new(shape_tool::ShapeTool::new()))).expect("unique id");
    reg.register(color_picker::color_picker_info(), Box::new(|| Box::new(color_picker::ColorPickerTool::new()))).expect("unique id");
    reg.register(magnify::magnify_info(), Box::new(|| Box::new(magnify::MagnifyTool::new()))).expect("unique id");
    reg.register(measure_tool::measure_info(), Box::new(|| Box::new(measure_tool::MeasureTool::new()))).expect("unique id");
    reg.register(align_tool::align_info(), Box::new(|| Box::new(align_tool::AlignTool::new()))).expect("unique id");
    reg.register(move_tool::move_info(), { let f = frame.clone(); Box::new(move || Box::new(move_tool::MoveTool::new(f.clone()))) }).expect("unique id");
    reg.register(transform_tool::rotate_info(), { let f = frame.clone(); Box::new(move || Box::new(transform_tool::TransformTool::rotate(f.clone()))) }).expect("unique id");
    reg.register(transform_tool::scale_info(), { let f = frame.clone(); Box::new(move || Box::new(transform_tool::TransformTool::scale(f.clone()))) }).expect("unique id");
    for kind in [quad_tool::Kind::Unified, quad_tool::Kind::Shear, quad_tool::Kind::Perspective, quad_tool::Kind::Handle, quad_tool::Kind::Depth] {
        let f = frame.clone();
        reg.register(quad_tool::info(kind), Box::new(move || Box::new(quad_tool::QuadTool::new(kind, f.clone())))).expect("unique id");
    }
    reg.register(cage_tool::cage_info(), Box::new(|| Box::new(cage_tool::CageTool::new()))).expect("unique id");
    reg.register(mypaint_tool::info(), Box::new(|| Box::new(mypaint_tool::MyPaintTool::new()))).expect("unique id");
    reg.register(npd_tool::npd_info(), Box::new(|| Box::new(npd_tool::NpdTool::new()))).expect("unique id");
    reg.register(warp_tool::warp_info(), Box::new(|| Box::new(warp_tool::WarpTool::new()))).expect("unique id");
    reg.register(crop_tool::crop_info(), Box::new(|| Box::new(crop_tool::CropTool::new()))).expect("unique id");
    reg.register(flip_tool::flip_info(), Box::new(|| Box::new(flip_tool::FlipTool::new()))).expect("unique id");
    reg.register(bucket_fill::bucket_fill_info(), Box::new(|| Box::new(bucket_fill::BucketFillTool::new()))).expect("unique id");
    reg.register(text_tool::text_info(), Box::new(|| Box::new(text_tool::TextTool::new()))).expect("unique id");
    reg.register(gradient::gradient_info(), Box::new(|| Box::new(gradient::GradientTool::new()))).expect("unique id");
    reg.register(paint::paintbrush_info(), Box::new(|| Box::new(paint::PaintTool::paintbrush()))).expect("unique id");
    reg.register(paint::pencil_info(), Box::new(|| Box::new(paint::PaintTool::pencil()))).expect("unique id");
    reg.register(paint::airbrush_info(), Box::new(|| Box::new(paint::PaintTool::airbrush()))).expect("unique id");
    reg.register(paint::ink_info(), Box::new(|| Box::new(paint::PaintTool::ink()))).expect("unique id");
    for heal in [false, true] {
        let source = if heal { sources.heal.clone() } else { sources.clone.clone() };
        let info = if heal { clone_tool::heal_info() } else { clone_tool::clone_info() };
        reg.register(info, Box::new(move || Box::new(clone_tool::CloneTool::new(heal, source.clone())))).expect("unique id");
    }
    {
        let (source, frame) = (sources.clone.clone(), clone_tool::Frame::default());
        reg.register(clone_tool::perspective_info(), Box::new(move || Box::new(clone_tool::CloneTool::perspective(source.clone(), frame.clone())))).expect("unique id");
    }
    reg.register(seamless_tool::seamless_info(), Box::new(|| Box::new(seamless_tool::SeamlessTool::new()))).expect("unique id");
    reg.register(paint::eraser_info(), Box::new(|| Box::new(paint::PaintTool::eraser()))).expect("unique id");
    for kind in [retouch_tool::Kind::Smudge, retouch_tool::Kind::Convolve, retouch_tool::Kind::DodgeBurn] {
        reg.register(retouch_tool::info(kind), Box::new(move || Box::new(retouch_tool::RetouchTool::new(kind)))).expect("unique id");
    }
}
