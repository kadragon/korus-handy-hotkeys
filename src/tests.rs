use super::{ActionId, Button, DocumentAutomation, OpenResult, request_action, unique_button};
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
    expected_action: ActionId,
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
            expected_action: ActionId::DocumentInformation,
        }
    }

    fn assert_skips(&self) {
        assert_eq!(
            request_action(self, self.expected_action),
            OpenResult::Skipped
        );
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

    fn resolve(&self, _window: u8, action: ActionId) -> Option<u8> {
        assert_eq!(action, self.expected_action);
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
    assert_eq!(
        request_action(&fixture, ActionId::DocumentInformation),
        OpenResult::Invoked
    );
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
    assert_eq!(
        request_action(&fixture, ActionId::DocumentInformation),
        OpenResult::Uncertain
    );
    assert_eq!(fixture.invoked.get(), 1);
}

#[test]
fn invokes_only_the_action_configured_for_each_synthetic_mode() {
    for (window, action) in [
        (2, ActionId::Approve),
        (3, ActionId::Receive),
        (4, ActionId::Reject),
        (5, ActionId::CompleteApproval),
    ] {
        let mut fixture = Fixture::new(
            [Window::Document(window); 3],
            [vec![enabled_button()], vec![enabled_button()]],
        );
        fixture.expected_action = action;
        assert_eq!(request_action(&fixture, action), OpenResult::Invoked);
        assert_eq!(fixture.invoked.get(), 1);
    }
    let mut fixture = Fixture::new([Window::Document(4)], [vec![]]);
    fixture.expected_action = ActionId::Approve;
    fixture.assert_skips();
}

#[test]
fn information_alias_is_exact_and_shares_the_unique_button_gate() {
    let action = ActionId::DocumentInformation;
    let matching = |labels: &[&str]| {
        labels
            .iter()
            .filter_map(|&label| {
                (label == action.label() || Some(label) == action.alternate_label())
                    .then(enabled_button)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(unique_button(matching(&["결재", "결재정보"])), Some(1));
    assert_eq!(unique_button(matching(&["결재정보 열기"])), None);
    assert_eq!(unique_button(matching(&[action.label(), "결재정보"])), None);
}
