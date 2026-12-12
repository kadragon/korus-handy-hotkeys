use serde::{Deserialize, Serialize};

const LETTER_SCANS: [u32; 26] = [
    0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19,
    0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct AltLetter(u8);

impl AltLetter {
    pub(crate) const DEFAULT: Self = Self(b'I');

    pub(crate) fn scan(self) -> u32 {
        LETTER_SCANS[usize::from(self.0 - b'A')]
    }
}

impl TryFrom<String> for AltLetter {
    type Error = &'static str;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        let (modifier, key) = raw.split_once('+').ok_or("Expected Alt+Letter")?;
        match key.as_bytes() {
            [letter] if modifier.eq_ignore_ascii_case("Alt") && letter.is_ascii_alphabetic() => {
                Ok(Self(letter.to_ascii_uppercase()))
            }
            _ => Err("Expected Alt+Letter; system shortcuts and non-letter keys are reserved"),
        }
    }
}

impl From<AltLetter> for String {
    fn from(binding: AltLetter) -> Self {
        format!("Alt+{}", char::from(binding.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Mapping {
    pub(crate) document_information: AltLetter,
    #[serde(default = "enabled_by_default")]
    pub(crate) enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

impl Default for Mapping {
    fn default() -> Self {
        Self {
            document_information: AltLetter::DEFAULT,
            enabled: true,
        }
    }
}

impl Mapping {
    pub(crate) fn active(self, paused: bool) -> Option<AltLetter> {
        (self.enabled && !paused).then_some(self.document_information)
    }

    pub(crate) fn apply(&mut self, text: &str) -> Result<(), toml::de::Error> {
        *self = toml::from_str(text)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_the_active_binding_and_disabled_setting() {
        let mut mapping = Mapping::default();
        mapping
            .apply("document_information = 'alt+j'\nenabled = false")
            .unwrap();
        assert_eq!(mapping.document_information.scan(), 0x24);
        assert_eq!(mapping.active(false), None);
        assert_eq!(
            toml::from_str::<Mapping>(&toml::to_string(&mapping).unwrap()).unwrap(),
            mapping
        );
    }

    #[test]
    fn rejects_reserved_and_duplicate_assignments_without_replacing_the_active_mapping() {
        let mut mapping = Mapping::default();
        mapping.apply("document_information = 'Alt+K'").unwrap();
        for invalid in [
            "",
            "document_information = 'Alt+Tab'",
            "document_information = 'Alt+F4'",
            "document_information = 'Alt+K'\ndocument_information = 'Alt+I'",
        ] {
            assert!(mapping.apply(invalid).is_err());
            assert_eq!(String::from(mapping.active(false).unwrap()), "Alt+K");
        }
        assert_eq!(mapping.active(true), None);
    }
}
