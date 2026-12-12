use crate::ActionId;

pub(crate) fn physical_action(scan: u32, extended: bool) -> Option<ActionId> {
    (scan == 0x17 && !extended).then_some(ActionId::DocumentInformation)
}

#[derive(Default)]
pub(crate) enum HeldShortcut<Window> {
    #[default]
    Released,
    PassedThrough,
    Captured(Window),
}

impl<Window: Copy + Eq> HeldShortcut<Window> {
    pub(crate) fn update(
        &mut self,
        down: bool,
        modifiers_match: bool,
        foreground: Option<Window>,
        dispatch: impl FnOnce(Window) -> bool,
    ) -> bool {
        let owned = matches!(*self, Self::Captured(document) if Some(document) == foreground);
        if !down {
            *self = Self::Released;
            return owned;
        }
        if matches!(*self, Self::Released)
            && modifiers_match
            && let Some(document) = foreground
            && dispatch(document)
        {
            *self = Self::Captured(document);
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
    use std::cell::Cell;

    #[test]
    fn tab_function_keys_and_unbound_physical_keys_pass_through() {
        assert_eq!(physical_action(0x0f, false), None); // Tab
        assert_eq!(physical_action(0x3e, false), None); // F4
        assert_eq!(physical_action(0x18, false), None);
        assert_eq!(physical_action(0x17, true), None);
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
    fn changing_focus_forfeits_the_press_without_retargeting() {
        let mut state = HeldShortcut::default();
        assert!(state.update(true, true, Some((1, 1)), |_| true));
        for candidate in [Some((1, 2)), None, Some((2, 1)), Some((1, 1))] {
            assert!(!state.update(true, true, candidate, |_| panic!("retargeted")));
        }
        assert!(!state.update(false, false, Some((1, 1)), |_| panic!("released")));
    }

    #[test]
    fn passes_first_unmatched_press_and_drops_busy_requests_without_retry() {
        let mut state = HeldShortcut::default();
        assert!(!state.update(true, false, Some(1), |_| panic!("wrong modifiers")));
        assert!(!state.update(true, true, Some(1), |_| panic!("already held")));
        assert!(!state.update(false, false, Some(1), |_| panic!("released")));
        assert!(!state.update(true, true, None, |_| panic!("no foreground document")));
        assert!(!state.update(false, false, None, |_| panic!("released")));
        assert!(!state.update(true, true, Some(1), |_| false));
        assert!(!state.update(true, true, Some(1), |_| panic!("retried")));
    }
}
