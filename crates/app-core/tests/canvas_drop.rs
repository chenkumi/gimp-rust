//! 拖到畫布上的顏色與通道(`gimpdisplayshell-dnd.c`)。

use app_core::{Intent, Session};
use gimp_engine::Rgba;

fn settle(s: &Session) {
    s.host().executor().flush();
    s.pump();
}

#[test]
fn a_dropped_colour_fills_without_becoming_the_foreground_and_a_channel_becomes_a_layer() {
    let s = Session::new(64, 64);
    let foreground = s.host().foreground();
    s.dispatch(Intent::DropColor(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }));
    settle(&s);
    // 作用中圖層本身的像素(示範影像的上層不是一般模式)。
    let c = s.layer_color_at((10, 10)).unwrap();
    assert!(c.r > 0.99 && c.g < 0.01 && c.b < 0.01, "filled with the dropped colour: {c:?}");
    assert_eq!(s.host().foreground(), foreground, "the foreground stays");
    s.dispatch(Intent::SelectAll);
    s.dispatch(Intent::SaveToChannel);
    settle(&s);
    let (channel, layers) = (s.model().channels[0].id, s.model().layers.len());
    s.dispatch(Intent::LayerFromChannel(channel));
    settle(&s);
    assert_eq!(s.model().layers.len(), layers + 1);
    // The whole-image channel is white, and the new layer is on top.
    let c = s.color_at((10, 10)).unwrap();
    assert!(c.r > 0.99 && c.g > 0.99 && c.b > 0.99, "the channel's grey: {c:?}");
}
