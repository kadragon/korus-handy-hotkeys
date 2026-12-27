use crate::ActionId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const LETTER_SCANS: [u32; 26] = [
    0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19,
    0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct AltLetter(u8);

impl AltLetter {
    pub(crate) const DEFAULT: Self = Self(b'I');

    #[cfg(windows)]
    pub(crate) fn from_index(index: usize) -> Self {
        Self(b'A' + index as u8)
    }

    pub(crate) fn index(self) -> usize {
        usize::from(self.0 - b'A')
    }

    pub(crate) fn from_scan(scan: u32, extended: bool) -> Option<Self> {
        if extended {
            return None;
        }
        let index = LETTER_SCANS.iter().position(|&letter| letter == scan)?;
        Some(Self(b'A' + index as u8))
    }
}

impl TryFrom<String> for AltLetter {
    type Error = &'static str;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        let (modifier, key) = raw
            .split_once('+')
            .ok_or("Alt+영문자 형식으로 입력하세요.")?;
        match key.as_bytes() {
            [letter] if modifier.eq_ignore_ascii_case("Alt") && letter.is_ascii_alphabetic() => {
                Ok(Self(letter.to_ascii_uppercase()))
            }
            _ => Err(
                "Alt+영문자 형식으로 입력하세요. 시스템 단축키와 영문자가 아닌 키는 쓸 수 없습니다.",
            ),
        }
    }
}

impl From<AltLetter> for String {
    fn from(binding: AltLetter) -> Self {
        format!("Alt+{}", char::from(binding.0))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub(crate) key: Option<AltLetter>,
    #[serde(default)]
    pub(crate) enabled: bool,
}

impl Binding {
    pub(crate) fn active_key(self) -> Option<AltLetter> {
        self.key.filter(|_| self.enabled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) action: ActionId,
    pub(crate) current: Binding,
    pub(crate) imported: Binding,
}

impl Change {
    pub(crate) fn arms_immediate_action(self) -> bool {
        let imported = self.imported.active_key();
        self.action.may_take_effect_immediately()
            && imported.is_some()
            && imported != self.current.active_key()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Mapping {
    actions: BTreeMap<ActionId, Binding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMapping {
    actions: Option<BTreeMap<ActionId, Binding>>,
    document_information: Option<AltLetter>,
    enabled: Option<bool>,
}

impl Default for Mapping {
    fn default() -> Self {
        Self {
            actions: BTreeMap::from([(
                ActionId::DocumentInformation,
                Binding {
                    key: Some(AltLetter::DEFAULT),
                    enabled: true,
                },
            )]),
        }
    }
}

impl Mapping {
    #[cfg(windows)]
    pub(crate) fn empty() -> Self {
        Self {
            actions: BTreeMap::new(),
        }
    }

    pub(crate) fn binding(&self, action: ActionId) -> Binding {
        self.actions.get(&action).copied().unwrap_or_default()
    }

    pub(crate) fn replace(&mut self, action: ActionId, binding: Binding) -> Result<(), String> {
        let mut next = self.clone();
        if binding == Binding::default() {
            next.actions.remove(&action);
        } else {
            next.actions.insert(action, binding);
        }
        *self = next.validate()?;
        Ok(())
    }

    pub(crate) fn active(&self) -> [Option<ActionId>; 26] {
        let mut active = [None; 26];
        for (&action, binding) in &self.actions {
            if let Some(key) = binding.active_key() {
                active[key.index()] = Some(action);
            }
        }
        active
    }

    pub(crate) fn changes(&self, imported: &Self) -> Vec<Change> {
        let mut changes: Vec<_> = ActionId::ALL
            .iter()
            .map(|&action| Change {
                action,
                current: self.binding(action),
                imported: imported.binding(action),
            })
            .filter(|change| change.current != change.imported)
            .collect();
        changes.sort_by_key(|change| !change.arms_immediate_action());
        changes
    }

    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        // Serde also accepts positional arrays for structs, bypassing named binding fields.
        let root = toml::de::DeTable::parse(text).map_err(|error| error.to_string())?;
        if let Some(actions) = root
            .get_ref()
            .get("actions")
            .and_then(|v| v.get_ref().as_table())
            && let Some((name, _)) = actions.iter().find(|(_, v)| !v.get_ref().is_table())
        {
            return Err(format!(
                "actions.{} 설정은 TOML 표로 입력하세요.",
                name.get_ref()
            ));
        }
        let file =
            FileMapping::deserialize(toml::Deserializer::from(root)).map_err(|mut error| {
                error.set_input(Some(text));
                error.to_string()
            })?;
        match (file.actions, file.document_information, file.enabled) {
            (Some(actions), None, None) => Self { actions }.validate(),
            (None, Some(key), enabled) => Ok(Self {
                actions: BTreeMap::from([(
                    ActionId::DocumentInformation,
                    Binding {
                        key: Some(key),
                        enabled: enabled.unwrap_or(true),
                    },
                )]),
            }),
            _ => Err("[actions] 표나 이전 document_information 설정 중 하나를 사용하세요.".into()),
        }
    }

    fn validate(self) -> Result<Self, String> {
        let mut assigned: [Option<ActionId>; 26] = [None; 26];
        for (&action, binding) in &self.actions {
            if let Some(key) = binding.key {
                if let Some(other) = assigned[key.index()].replace(action) {
                    return Err(format!(
                        "{} 단축키가 '{}'와 '{}'에 함께 지정되어 있습니다.",
                        String::from(key),
                        other.label(),
                        action.label()
                    ));
                }
            } else if binding.enabled {
                return Err(format!(
                    "'{}' 기능을 사용하려면 Alt+영문자 단축키를 지정하세요.",
                    action.label()
                ));
            }
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_the_active_binding_and_disabled_setting() {
        let mapping = Mapping::parse("document_information = 'alt+j'\nenabled = false").unwrap();
        assert_eq!(
            mapping.binding(ActionId::DocumentInformation).key,
            AltLetter::from_scan(0x24, false)
        );
        assert_eq!(mapping.active(), [None; 26]);
        assert_eq!(
            Mapping::parse(&toml::to_string(&mapping).unwrap()).unwrap(),
            mapping
        );
    }

    #[test]
    fn rejects_reserved_and_duplicate_assignments_without_replacing_the_active_mapping() {
        for invalid in [
            "",
            "document_information = 'Alt+Tab'",
            "document_information = 'Alt+F4'",
            "actions.approve = { key = 'Alt+A', enable = true }",
            "document_information = 'Alt+I'\n[actions.approve]\nkey = 'Alt+A'\nenabled = true",
            "document_information = 'Alt+K'\ndocument_information = 'Alt+I'",
            "[actions.approve]\nenabled = true",
            "[actions.approve]\nkey = 'Alt+I'\n[actions.reject]\nkey = 'alt+i'",
        ] {
            assert!(Mapping::parse(invalid).is_err());
        }

        let mut mapping = Mapping::default();
        let binding = Binding {
            key: Some(AltLetter::DEFAULT),
            enabled: false,
        };
        let error = mapping.replace(ActionId::Approve, binding).unwrap_err();
        assert!(error.contains("Alt+I"));
        assert!(error.contains(ActionId::Approve.label()));
        assert_eq!(mapping, Mapping::default());
    }

    #[test]
    fn requires_named_fields_for_action_bindings() {
        for invalid in [
            "actions.approve = ['Alt+A', true]",
            "actions.approve = ['Alt+A', true, { enabled = false }]",
        ] {
            let error = Mapping::parse(invalid).unwrap_err();
            assert!(error.contains("approve"), "{error}");
        }
        let inline = Mapping::parse("actions.approve = { key = 'Alt+A', enabled = true }").unwrap();
        assert_eq!(inline.active()[0], Some(ActionId::Approve));
    }

    #[test]
    fn explicitly_binds_multiple_actions_without_arming_unconfigured_or_disabled_actions() {
        let defaults = Mapping::default();
        for &action in ActionId::ALL {
            if action != ActionId::DocumentInformation {
                assert_eq!(defaults.binding(action), Binding::default());
                assert!(action.may_take_effect_immediately());
            }
        }
        let mapping = Mapping::parse(concat!(
            "[actions.approve]\nkey = 'Alt+A'\nenabled = true\n",
            "[actions.receive]\nkey = 'Alt+R'\nenabled = true\n",
            "[actions.reject]\nkey = 'Alt+J'\n",
        ))
        .unwrap();
        let active = mapping.active();
        assert_eq!(active[0], Some(ActionId::Approve));
        assert_eq!(active[17], Some(ActionId::Receive));
        assert_eq!(active.into_iter().flatten().count(), 2);
        assert_eq!(
            Mapping::parse(&toml::to_string(&mapping).unwrap()).unwrap(),
            mapping
        );
        assert_eq!(
            Mapping::parse(&toml::to_string(&Mapping::parse("[actions]").unwrap()).unwrap())
                .unwrap()
                .active(),
            [None; 26],
        );
    }

    #[test]
    fn lists_only_changed_actions_with_newly_armed_immediate_commands_first() {
        let current = Mapping::parse(concat!(
            "[actions.document_information]\nkey = 'Alt+I'\nenabled = true\n",
            "[actions.print]\nkey = 'Alt+P'\nenabled = true\n",
            "[actions.receive]\nkey = 'Alt+R'\n",
        ))
        .unwrap();
        let imported = Mapping::parse(concat!(
            "[actions.document_information]\nkey = 'Alt+I'\nenabled = true\n",
            "[actions.receive]\nkey = 'Alt+R'\nenabled = true\n",
            "[actions.approve]\nkey = 'Alt+A'\nenabled = true\n",
        ))
        .unwrap();
        let key = |letter: &str| Some(AltLetter::try_from(format!("Alt+{letter}")).unwrap());
        let armed = |letter| Binding {
            key: key(letter),
            enabled: true,
        };
        assert_eq!(
            current.changes(&imported),
            [
                Change {
                    action: ActionId::Approve,
                    current: Binding::default(),
                    imported: armed("A"),
                },
                Change {
                    action: ActionId::Receive,
                    current: Binding {
                        key: key("R"),
                        enabled: false,
                    },
                    imported: armed("R"),
                },
                Change {
                    action: ActionId::Print,
                    current: armed("P"),
                    imported: Binding::default(),
                },
            ]
        );
        assert!(imported.changes(&imported).is_empty());

        let moved = Mapping::parse("[actions.receive]\nkey = 'Alt+E'\nenabled = true").unwrap();
        assert!(imported.changes(&moved)[0].arms_immediate_action());
        assert!(!moved.changes(&Mapping::parse("[actions]").unwrap())[0].arms_immediate_action());
    }
}
