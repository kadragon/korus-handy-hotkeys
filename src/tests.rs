use super::{Button, DocumentAutomation, OpenResult, request_information, unique_button};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

#[derive(Clone, Copy)]
enum Window {
    Document(u8),
    Unrelated,
    Modal,
}

struct Fixture {
    windows: RefCell<VecDeque<Window>>,
    matching_buttons: RefCell<VecDeque<Vec<Button<u8>>>>,
    supports_invoke: bool,
    uncertain: bool,
    invoked: Cell<usize>,
}

impl Fixture {
    fn new(
        windows: impl Into<VecDeque<Window>>,
        buttons: impl Into<VecDeque<Vec<Button<u8>>>>,
    ) -> Self {
        Self {
            windows: RefCell::new(windows.into()),
            matching_buttons: RefCell::new(buttons.into()),
            supports_invoke: true,
            uncertain: false,
            invoked: Cell::new(0),
        }
    }

    fn assert_skips(&self) {
        assert_eq!(request_information(self), OpenResult::Skipped);
        assert_eq!(self.invoked.get(), 0);
    }
}

impl DocumentAutomation for Fixture {
    type Window = u8;
    type Target = u8;
    type Invocation = u8;

    fn foreground_document(&self) -> Option<u8> {
        match self.windows.borrow_mut().pop_front().unwrap() {
            Window::Document(id) => Some(id),
            Window::Unrelated | Window::Modal => None,
        }
    }

    fn resolve(&self, _window: u8) -> Option<u8> {
        unique_button(self.matching_buttons.borrow_mut().pop_front().unwrap())
    }

    fn prepare_invocation(&self, target: &u8) -> Option<u8> {
        self.supports_invoke.then_some(*target)
    }

    fn same_target(&self, first: &u8, current: &u8) -> bool {
        first == current
    }

    fn invoke(&self, invocation: u8) -> OpenResult {
        assert_eq!(invocation, 1);
        self.invoked.set(self.invoked.get() + 1);
        if self.uncertain {
            OpenResult::Uncertain
        } else {
            OpenResult::Invoked
        }
    }
}

const DOCUMENT: Window = Window::Document(1);

fn enabled_button() -> Button<u8> {
    Button {
        target: 1,
        visible: true,
        enabled: true,
    }
}

#[test]
fn invokes_a_stable_unique_target_once() {
    let fixture = Fixture::new(
        [DOCUMENT; 3],
        [vec![enabled_button()], vec![enabled_button()]],
    );
    assert_eq!(request_information(&fixture), OpenResult::Invoked);
    assert_eq!(fixture.invoked.get(), 1);
}

#[test]
fn skips_missing_duplicate_hidden_and_disabled_targets() {
    let hidden = || Button {
        visible: false,
        ..enabled_button()
    };
    let disabled = Button {
        enabled: false,
        ..enabled_button()
    };
    for buttons in [
        vec![],
        vec![enabled_button(), enabled_button()],
        vec![enabled_button(), hidden()],
        vec![hidden()],
        vec![disabled],
    ] {
        Fixture::new([DOCUMENT], [buttons]).assert_skips();
    }
}

#[test]
fn skips_a_replaced_or_disappearing_target() {
    let replacement = Button {
        target: 2,
        ..enabled_button()
    };
    for current in [vec![replacement], vec![]] {
        Fixture::new([DOCUMENT; 2], [vec![enabled_button()], current]).assert_skips();
    }
}

#[test]
fn skips_background_and_modal_windows() {
    for window in [Window::Unrelated, Window::Modal] {
        Fixture::new([window], []).assert_skips();
    }
}

#[test]
fn skips_focus_and_modal_changes_during_resolution() {
    Fixture::new([DOCUMENT, Window::Document(2)], [vec![enabled_button()]]).assert_skips();
    for changed in [Window::Unrelated, Window::Modal, Window::Document(2)] {
        Fixture::new(
            [DOCUMENT, DOCUMENT, changed],
            [vec![enabled_button()], vec![enabled_button()]],
        )
        .assert_skips();
    }
}

#[test]
fn skips_when_invoke_pattern_is_unsupported() {
    let mut fixture = Fixture::new([DOCUMENT], [vec![enabled_button()]]);
    fixture.supports_invoke = false;
    fixture.assert_skips();
}

#[test]
fn never_retries_an_uncertain_invocation() {
    let mut fixture = Fixture::new(
        [DOCUMENT; 3],
        [vec![enabled_button()], vec![enabled_button()]],
    );
    fixture.uncertain = true;
    assert_eq!(request_information(&fixture), OpenResult::Uncertain);
    assert_eq!(fixture.invoked.get(), 1);
}
