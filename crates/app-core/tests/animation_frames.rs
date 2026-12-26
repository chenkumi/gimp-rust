//! Filters > Animation > Playback 的影格。
use app_core::{Intent, Session};

#[test]
fn every_layer_becomes_a_timed_frame() {
    let s = Session::new(64, 32);
    s.dispatch(Intent::AddLayer);
    s.host().executor().flush();
    s.pump();
    let layers = s.model().layers.len();
    let (size, frames) = s.animation_frames((32, 32)).unwrap();
    assert_eq!(size, (32, 16));
    assert_eq!(frames.len(), layers);
    assert!(frames.iter().all(|(ms, pixels)| *ms == 100 && pixels.len() == 32 * 16 * 4));
}
