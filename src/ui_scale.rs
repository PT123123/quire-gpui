use gpui::{Pixels, px as gpui_px};
use std::sync::atomic::{AtomicU32, Ordering};

static UI_SCALE: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
const ZOOM_STEPS: [f32; 13] = [
    0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0,
];

pub fn get() -> f32 {
    f32::from_bits(UI_SCALE.load(Ordering::Relaxed))
}

pub fn set(scale: f32) {
    UI_SCALE.store(scale.clamp(0.5, 3.0).to_bits(), Ordering::Relaxed);
}

pub fn step(scale: f32, direction: i32) -> f32 {
    if direction > 0 {
        ZOOM_STEPS
            .iter()
            .copied()
            .find(|candidate| *candidate > scale + 0.001)
            .unwrap_or(3.0)
    } else {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|candidate| *candidate < scale - 0.001)
            .unwrap_or(0.5)
    }
}

pub fn px(value: f32) -> Pixels {
    px_at(get(), value)
}

/// Size `value` at an explicit scale. Use this when a value was captured at
/// one scale but is consumed later (typically inside a paint-time closure)
/// after the ambient scale may have changed.
pub fn px_at(scale: f32, value: f32) -> Pixels {
    gpui_px(value * scale)
}

/// Temporarily run with a different ambient scale. The main panel draws at
/// the user's UI zoom while the sidebar stays at 1.0; the guard restores the
/// previous value even if the closure unwinds.
pub struct ScaleGuard {
    previous: f32,
}

pub fn scope(scale: f32) -> ScaleGuard {
    let previous = get();
    set(scale);
    ScaleGuard { previous }
}

impl Drop for ScaleGuard {
    fn drop(&mut self) {
        set(self.previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_is_shared_and_clamped() {
        set(1.2);
        assert!((get() - 1.2).abs() < f32::EPSILON);
        assert!((f32::from(px(10.)) - 12.).abs() < f32::EPSILON);
        assert_eq!(step(1., 1), 1.1);
        assert_eq!(step(1., -1), 0.9);
        assert_eq!(step(3., 1), 3.);
        assert_eq!(step(0.5, -1), 0.5);
        assert_eq!(step(1.02, 1), 1.1);
        assert_eq!(step(1.02, -1), 1.);
        set(4.);
        assert_eq!(get(), 3.);
        set(0.1);
        assert_eq!(get(), 0.5);
        set(1.);
    }

    #[test]
    fn a_scope_sets_the_ambient_scale_and_restores_it() {
        set(1.25);
        {
            let _scope = scope(1.0);
            assert_eq!(get(), 1.0);
            assert!((f32::from(px(10.)) - 10.).abs() < f32::EPSILON);
            assert!((f32::from(px_at(2.0, 10.)) - 20.).abs() < f32::EPSILON);
        }
        assert_eq!(get(), 1.25);
        set(1.);
    }
}
