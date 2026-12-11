use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub struct OpaqueId(String);

impl<'de> Deserialize<'de> for OpaqueId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

impl OpaqueId {
    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        if value.is_empty() {
            return Err(IdError::Empty);
        }
        if value.trim() != value {
            return Err(IdError::SurroundingWhitespace);
        }
        if value.len() > 128 {
            return Err(IdError::TooLong);
        }
        if value.chars().any(char::is_control) {
            return Err(IdError::ControlCharacter);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for OpaqueId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdError {
    Empty,
    SurroundingWhitespace,
    TooLong,
    ControlCharacter,
}

impl fmt::Display for IdError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Empty => "identifier must not be empty",
            Self::SurroundingWhitespace => "identifier must not have surrounding whitespace",
            Self::TooLong => "identifier must be at most 128 UTF-8 bytes",
            Self::ControlCharacter => "identifier must not contain control characters",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for IdError {}

#[cfg(test)]
mod tests {
    use super::{IdError, OpaqueId};

    #[test]
    fn accepts_opaque_ids_without_interpreting_their_format() {
        for value in ["module/example:v1", "0174c8f0-opaque", "идентификатор"] {
            let id = OpaqueId::new(value).unwrap();
            assert_eq!(id.as_str(), value);
            assert_eq!(id.to_string(), value);
        }
    }

    #[test]
    fn rejects_empty_ids() {
        assert_eq!(OpaqueId::new(""), Err(IdError::Empty));
    }

    #[test]
    fn rejects_surrounding_whitespace() {
        assert_eq!(OpaqueId::new(" id"), Err(IdError::SurroundingWhitespace));
        assert_eq!(OpaqueId::new("id\n"), Err(IdError::SurroundingWhitespace));
    }

    #[test]
    fn rejects_ids_longer_than_128_utf8_bytes() {
        assert_eq!(OpaqueId::new("é".repeat(65)), Err(IdError::TooLong));
    }

    #[test]
    fn rejects_embedded_control_characters() {
        assert_eq!(
            OpaqueId::new("module\u{7f}id"),
            Err(IdError::ControlCharacter)
        );
    }

    #[test]
    fn serde_round_trip_keeps_the_opaque_string() {
        let id = OpaqueId::new("opaque-id").unwrap();
        let json = serde_json::to_string(&id).unwrap();
        let decoded: OpaqueId = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, id);
    }

    #[test]
    fn serde_deserialization_applies_id_validation() {
        for json in ["\"\"", "\" padded\"", "\"bad\\nvalue\""] {
            assert!(serde_json::from_str::<OpaqueId>(json).is_err());
        }
    }
}
