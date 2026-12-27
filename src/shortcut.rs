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

pub(crate) struct AltTap<W> {
    held: [bool; 2],
    candidate: Option<(W, bool)>,
}

impl<W> Default for AltTap<W> {
    fn default() -> Self {
        Self {
            held: [false; 2],
            candidate: None,
        }
    }
}

impl<W: Copy + Eq> AltTap<W> {
    pub(crate) fn is_held(&self, side: usize) -> bool {
        self.held[side]
    }

    pub(crate) fn alternate(
        &mut self,
        side: usize,
        down: bool,
        foreground: Option<W>,
        cancel: bool,
    ) -> Option<(W, bool)> {
        if down {
            if !self.held[side] {
                self.held[side] = true;
                self.candidate = foreground
                    .filter(|_| !self.held[1 - side])
                    .map(|document| (document, cancel));
            }
            return None;
        }
        self.held[side] = false;
        self.candidate
            .take()
            .filter(|(document, _)| Some(*document) == foreground)
    }

    pub(crate) fn interrupt(&mut self) {
        self.candidate = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AltLetter;
    use std::cell::Cell;

    #[test]
    fn physical_letter_rows_match_the_displayed_chords() {
        for (first_scan, row) in [(0x10, "QWERTYUIOP"), (0x1e, "ASDFGHJKL"), (0x2c, "ZXCVBNM")] {
            for (offset, letter) in row.chars().enumerate() {
                let key = AltLetter::from_scan(first_scan + offset as u32, false).unwrap();
                assert_eq!(String::from(key), format!("Alt+{letter}"));
            }
        }
    }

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

    #[test]
    fn alt_taps_only_complete_on_the_original_foreground_without_other_input() {
        let mut alt = AltTap::default();
        assert!(!alt.is_held(0));
        assert_eq!(alt.alternate(0, true, Some(1), false), None);
        assert!(alt.is_held(0));
        assert_eq!(alt.alternate(0, true, Some(2), false), None);
        assert_eq!(alt.alternate(0, false, Some(1), false), Some((1, false)));
        alt.alternate(0, true, Some(1), true);
        assert_eq!(alt.alternate(0, false, Some(1), false), Some((1, true)));
        alt.alternate(0, true, Some(1), false);
        assert_eq!(alt.alternate(0, false, Some(2), false), None);
        for _ in [0x0f, 0x3e] {
            alt.alternate(0, true, Some(1), false);
            alt.interrupt();
            assert_eq!(alt.alternate(0, false, Some(1), false), None);
        }
        alt.alternate(0, true, Some(1), false);
        alt.alternate(1, true, Some(1), false);
        assert_eq!(alt.alternate(1, false, Some(1), false), None);
        assert_eq!(alt.alternate(0, false, Some(1), false), None);
    }
}
