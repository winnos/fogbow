//! Caret timing takes an elapsed clock supplied by its caller.
use std::time::Duration;

#[derive(Default)]
pub struct CaretBlink {
    last_input: Duration,
}
impl CaretBlink {
    pub fn reset(&mut self, now: Duration) {
        self.last_input = now;
    }
    pub fn visible(&self, now: Duration, pause: Duration, period: Duration) -> bool {
        let elapsed = now.saturating_sub(self.last_input);
        elapsed < pause
            || ((elapsed - pause).as_millis() / (period.as_millis() / 2).max(1)) % 2 == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caret_is_solid_while_typing_and_blinks_after_the_pause() {
        let mut blink = CaretBlink::default();
        let pause = Duration::from_millis(500);
        let period = Duration::from_millis(1060);
        let visible =
            |blink: &CaretBlink, ms| blink.visible(Duration::from_millis(ms), pause, period);
        assert!(visible(&blink, 499));
        assert!(!visible(&blink, 500));
        assert!(visible(&blink, 1030));
        blink.reset(Duration::from_millis(1100));
        assert!(visible(&blink, 1599));
        assert!(!visible(&blink, 1600));
    }
}
