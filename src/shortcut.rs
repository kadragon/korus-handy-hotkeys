use crate::ActionId;
use crate::config::AltLetter;

pub(crate) fn physical_action(
    scan: u32,
    extended: bool,
    binding: Option<AltLetter>,
) -> Option<ActionId> {
    (!extended && binding.is_some_and(|key| key.scan() == scan))
        .then_some(ActionId::DocumentInformation)
}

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
    use std::cell::Cell;

    #[test]
    fn tab_function_keys_and_unbound_physical_keys_pass_through() {
        let binding = Some(AltLetter::DEFAULT);
        assert_eq!(physical_action(0x0f, false, binding), None); // Tab
        assert_eq!(physical_action(0x3e, false, binding), None); // F4
        assert_eq!(physical_action(0x18, false, binding), None);
        assert_eq!(physical_action(0x17, true, binding), None);
        assert_eq!(physical_action(0x17, false, None), None);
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
