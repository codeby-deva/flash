//! How Flash's own pointer travels. The page that draws it and the engine that
//! waits for it use the same time, so a click never lands before the pointer.

/// How long the way to the next place takes, in milliseconds. Short ways are
/// quick, long ones still easy to follow.
pub fn travel(distance: f64, slow: bool) -> u64 {
    if slow {
        return 700;
    }
    if !distance.is_finite() {
        return 180;
    }
    (90.0 + distance.max(0.0).sqrt() * 5.0).min(260.0) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_is_quick_and_far_is_easy_to_follow() {
        assert_eq!(travel(0.0, false), 90);
        assert!(travel(100.0, false) < 150);
        assert_eq!(travel(5000.0, false), 260);
        assert_eq!(travel(f64::NAN, false), 180);
        assert_eq!(travel(10.0, true), 700);
    }
}
