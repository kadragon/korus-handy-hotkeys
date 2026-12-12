#[derive(Default)]
pub(crate) enum HeldShortcut {
    #[default]
    Released,
    PassedThrough,
    Captured,
}

impl HeldShortcut {
    pub(crate) fn update<Window>(
        &mut self,
        down: bool,
        modifiers_match: bool,
        foreground: Option<Window>,
        dispatch: impl FnOnce(Window) -> bool,
    ) -> bool {
        let owned = matches!(*self, Self::Captured);
        if !down {
            *self = Self::Released;
            return owned;
        }
        if matches!(*self, Self::Released)
            && modifiers_match
            && let Some(document) = foreground
            && dispatch(document)
        {
            *self = Self::Captured;
            return true;
        }
        if !owned {
            *self = Self::PassedThrough;
        }
        owned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AltLetter;
    use std::cell::Cell;

    #[test]
    fn tab_function_keys_and_extended_keys_are_not_physical_letters() {
        const SCAN_TAB: u32 = 0x0f;
        const SCAN_F4: u32 = 0x3e;
        assert_eq!(AltLetter::from_scan(SCAN_TAB, false), None);
        assert_eq!(AltLetter::from_scan(SCAN_F4, false), None);
        assert_eq!(AltLetter::from_scan(0x17, true), None);
        assert_eq!(AltLetter::from_scan(0x17, false), Some(AltLetter::DEFAULT));
    }

    #[test]
    fn dispatches_once_per_press_and_consumes_its_release() {
        let calls = Cell::new(0);
        let dispatch = |_| {
            calls.set(calls.get() + 1);
            true
        };
        let mut state = HeldShortcut::default();
        for _ in 0..2 {
            assert!(state.update(true, true, Some(1), dispatch));
            assert!(state.update(true, true, Some(1), dispatch));
            assert!(state.update(false, false, Some(1), dispatch));
        }
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn captured_press_does_not_leak_into_a_dialog_or_retarget() {
        let mut state = HeldShortcut::default();
        assert!(state.update(true, true, Some((1, 1)), |_| true));
        for candidate in [Some((1, 2)), None, Some((2, 1)), Some((1, 1))] {
            assert!(state.update(true, true, candidate, |_| panic!("retargeted")));
        }
        assert!(state.update(false, false, None::<(u8, u8)>, |_| panic!("released")));
    }

    #[test]
    fn passes_first_unmatched_press_without_reinterpreting_repeats() {
        let mut state = HeldShortcut::default();
        assert!(!state.update(true, false, Some(1), |_| panic!("wrong modifiers")));
        assert!(!state.update(true, true, Some(1), |_| panic!("already held")));
        assert!(!state.update(false, false, Some(1), |_| panic!("released")));
        assert!(!state.update(true, true, None::<u8>, |_| panic!("no foreground document")));
        assert!(!state.update(false, false, None::<u8>, |_| panic!("released")));
        assert!(!state.update(true, true, Some(1), |_| false));
        assert!(!state.update(true, true, Some(1), |_| panic!("retried")));
    }

    #[test]
    fn claimed_press_stays_consumed_even_when_dispatch_is_busy() {
        let mut state = HeldShortcut::default();
        assert!(state.update(true, true, Some(1), |_| true));
        assert!(state.update(true, true, Some(1), |_| panic!("retried")));
        assert!(state.update(false, false, Some(1), |_| panic!("released")));
    }
}
