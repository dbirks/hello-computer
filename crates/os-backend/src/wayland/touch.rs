//! Touch and pointer movement tracking.
//!
//! No key codes or key events are logged at any level. Absolute coordinates
//! are used only to decide whether physical movement occurred.

use std::time::Duration;

use evdev::AbsoluteAxisCode;

const DOUBLE_ESCAPE_WINDOW: Duration = Duration::from_millis(400);
const POINTER_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct Timing {
    last_escape: Option<Duration>,
    last_pointer: Option<Duration>,
}

impl Timing {
    pub(super) fn escape(&mut self, now: Duration) -> bool {
        let double = self.last_escape.is_some_and(|last| {
            now.checked_sub(last)
                .is_some_and(|elapsed| elapsed <= DOUBLE_ESCAPE_WINDOW)
        });
        self.last_escape = if double { None } else { Some(now) };
        double
    }

    pub(super) fn pointer(&mut self, now: Duration) -> bool {
        let send = self.last_pointer.is_none_or(|last| {
            now.checked_sub(last)
                .is_none_or(|elapsed| elapsed >= POINTER_INTERVAL)
        });
        if send {
            self.last_pointer = Some(now);
        }
        send
    }
}

/// Tracks one device's absolute position and contact state.
pub(super) struct TouchState {
    touch_capable: bool,
    contact: bool,
    tracking_id: Option<i32>,
    x: Option<i32>,
    y: Option<i32>,
}

impl TouchState {
    pub(super) fn new(touch_capable: bool) -> Self {
        Self {
            touch_capable,
            contact: false,
            tracking_id: None,
            x: None,
            y: None,
        }
    }

    pub(super) fn contact(&mut self, pressed: bool) {
        if self.contact == pressed {
            return;
        }
        self.contact = pressed;
        // The first position after a new contact is a baseline, not movement.
        self.x = None;
        self.y = None;
    }

    /// Returns true only for a real position change after a baseline exists.
    pub(super) fn absolute(&mut self, code: AbsoluteAxisCode, value: i32) -> bool {
        match code {
            AbsoluteAxisCode::ABS_MT_TRACKING_ID => {
                if self.tracking_id != Some(value) {
                    self.tracking_id = if value >= 0 { Some(value) } else { None };
                    self.contact = value >= 0;
                    self.x = None;
                    self.y = None;
                }
                false
            }
            AbsoluteAxisCode::ABS_X | AbsoluteAxisCode::ABS_MT_POSITION_X => self.update_x(value),
            AbsoluteAxisCode::ABS_Y | AbsoluteAxisCode::ABS_MT_POSITION_Y => self.update_y(value),
            _ => false,
        }
    }

    fn update_x(&mut self, value: i32) -> bool {
        let previous = self.x.replace(value);
        self.movement(previous, value)
    }

    fn update_y(&mut self, value: i32) -> bool {
        let previous = self.y.replace(value);
        self.movement(previous, value)
    }

    fn movement(&self, previous: Option<i32>, value: i32) -> bool {
        if previous == Some(value) || (self.touch_capable && !self.contact) {
            return false;
        }
        previous.is_some() && self.x.is_some() && self.y.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_escape_uses_400ms_window() {
        let mut timing = Timing::default();
        assert!(!timing.escape(Duration::from_millis(1_000)));
        assert!(timing.escape(Duration::from_millis(1_400)));
        assert!(!timing.escape(Duration::from_millis(1_500)));
    }

    #[test]
    fn pointer_is_rate_limited() {
        let mut timing = Timing::default();
        assert!(timing.pointer(Duration::from_millis(0)));
        assert!(!timing.pointer(Duration::from_millis(499)));
        assert!(timing.pointer(Duration::from_millis(500)));
    }

    #[test]
    fn resting_touch_is_not_movement() {
        let mut touch = TouchState::new(true);
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_MT_POSITION_X, 100));
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_MT_POSITION_Y, 200));
        touch.contact(true);
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_MT_POSITION_X, 100));
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_MT_POSITION_Y, 200));
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_MT_POSITION_X, 100));
        touch.contact(true);
        assert!(touch.absolute(AbsoluteAxisCode::ABS_MT_POSITION_X, 101));
    }

    #[test]
    fn tracking_id_establishes_contact_and_baseline() {
        let mut touch = TouchState::new(true);
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_MT_TRACKING_ID, 7));
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_MT_POSITION_X, 100));
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_MT_POSITION_Y, 200));
        assert!(touch.absolute(AbsoluteAxisCode::ABS_MT_POSITION_X, 101));
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_MT_TRACKING_ID, -1));
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_MT_POSITION_X, 102));
    }

    #[test]
    fn absolute_pointer_needs_a_changed_position() {
        let mut touch = TouchState::new(false);
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_X, 10));
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_Y, 20));
        assert!(!touch.absolute(AbsoluteAxisCode::ABS_X, 10));
        assert!(touch.absolute(AbsoluteAxisCode::ABS_Y, 21));
    }
}
