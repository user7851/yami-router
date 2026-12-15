use std::{collections::BTreeSet, fmt, marker::PhantomData};

use serde::{Deserialize, Deserializer, de};
use serde_json::Value;

const MAX_RULES: usize = 32;
const MAX_OPERATIONS: usize = 32;

/// Use the policy attached to the authenticated participant. Deserialization
/// always constructs a managed policy; only bootstrap can assign `owner()`.
#[derive(Clone, Debug)]
pub struct Access(Option<Rules>);

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Rules {
    #[serde(deserialize_with = "channels")]
    publish: Vec<(String, String)>,
    #[serde(deserialize_with = "channels")]
    subscribe: Vec<(String, String)>,
    #[serde(deserialize_with = "operations")]
    provide: BTreeSet<String>,
    #[serde(deserialize_with = "operations")]
    call: BTreeSet<String>,
}

impl Default for Access {
    fn default() -> Self {
        Self(Some(Rules::default()))
    }
}

impl<'de> Deserialize<'de> for Access {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AccessObject;

        impl<'de> de::Visitor<'de> for AccessObject {
            type Value = Access;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an access object")
            }

            fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Access, A::Error> {
                Rules::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(|rules| Access(Some(rules)))
            }
        }

        deserializer.deserialize_map(AccessObject)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Channel<'a> {
    namespace: &'a str,
    leaf: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AdmissionError {
    InvalidCommand,
    PermissionDenied,
}

impl Access {
    pub(super) fn is_managed(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn owner() -> Self {
        Self(None)
    }

    /// `channel` is derived once from the strictly decoded publication.
    pub(super) fn allows_publish(&self, channel: Option<Channel<'_>>) -> bool {
        self.rules()
            .is_none_or(|rules| contains(&rules.publish, channel))
    }

    /// Use in addition to routing's selector match, before enqueue or counting
    /// skipped deliveries. The publication's original bytes are unchanged.
    pub(super) fn allows_delivery(&self, channel: Option<Channel<'_>>) -> bool {
        self.rules()
            .is_none_or(|rules| contains(&rules.subscribe, channel))
    }

    /// Check only add or the new side of replace, after routing validates all
    /// selectors. Remove needs no ACL check against the session's own set.
    pub(super) fn allows_subscribe(&self, address: &Value) -> bool {
        self.rules().is_none_or(|rules| {
            let path = super::state_codec::parse_address(address, |step, _| step);
            let channel = match path.as_deref() {
                Some([namespace, leaf]) => Channel::new(namespace, leaf),
                _ => None,
            };
            contains(&rules.subscribe, channel)
        })
    }

    pub(super) fn check_call(&self, operation: &str) -> Result<(), AdmissionError> {
        if !super::valid_name(operation) {
            return Err(AdmissionError::InvalidCommand);
        }
        if self
            .rules()
            .is_some_and(|rules| !rules.call.contains(operation))
        {
            return Err(AdmissionError::PermissionDenied);
        }
        Ok(())
    }

    /// Validate the entire Activate batch before checking permissions. The
    /// returned set is ready for comparing with a previous declaration.
    pub(super) fn check_provide<'a>(
        &self,
        names: &'a [String],
    ) -> Result<BTreeSet<&'a str>, AdmissionError> {
        let names: BTreeSet<_> = names.iter().map(String::as_str).collect();
        if names.len() > MAX_OPERATIONS || !names.iter().all(|name| super::valid_name(name)) {
            return Err(AdmissionError::InvalidCommand);
        }
        if self
            .rules()
            .is_some_and(|rules| names.iter().any(|name| !rules.provide.contains(*name)))
        {
            return Err(AdmissionError::PermissionDenied);
        }
        Ok(names)
    }

    fn rules(&self) -> Option<&Rules> {
        self.0.as_ref()
    }
}

/// The input must come from the strict Next JSON decoder, which rejects
/// duplicate decoded keys before this function sees the document.
pub(super) fn classify_publication(document: &Value) -> Option<Channel<'_>> {
    fn only_entry(object: &Value) -> Option<(&str, &Value)> {
        let object = object.as_object()?;
        if object.len() != 1 {
            return None;
        }
        let (key, value) = object.iter().next()?;
        Some((key, value))
    }

    let (namespace, body) = only_entry(document)?;
    let (leaf, _) = only_entry(body)?;
    Channel::new(namespace, leaf)
}

impl<'a> Channel<'a> {
    fn new(namespace: &'a str, leaf: &'a str) -> Option<Self> {
        (valid_key(namespace) && valid_key(leaf)).then_some(Self { namespace, leaf })
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn contains(rules: &[(String, String)], channel: Option<Channel<'_>>) -> bool {
    channel.is_some_and(|channel| {
        rules
            .iter()
            .any(|(namespace, leaf)| namespace == channel.namespace && leaf == channel.leaf)
    })
}

fn channels<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<(String, String)>, D::Error> {
    let rules = limited_list::<D, Single<Single<bool>>>(deserializer)?;
    rules
        .into_iter()
        .map(|Single(namespace, Single(leaf, exact))| {
            if !exact || !valid_key(&namespace) || !valid_key(&leaf) {
                return Err(de::Error::custom(
                    "expected an exact two-key channel address",
                ));
            }
            Ok((namespace, leaf))
        })
        .collect()
}

fn operations<'de, D: Deserializer<'de>>(deserializer: D) -> Result<BTreeSet<String>, D::Error> {
    let rules = limited_list::<D, String>(deserializer)?;
    if !rules.iter().all(|rule| super::valid_name(rule)) {
        return Err(de::Error::custom("expected an exact operation name"));
    }
    Ok(rules.into_iter().collect())
}

fn limited_list<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Vec<T>, D::Error> {
    let list = Vec::<T>::deserialize(deserializer)?;
    if list.len() > MAX_RULES {
        return Err(de::Error::custom("access lists allow at most 32 entries"));
    }
    Ok(list)
}

// Preserve singleton cardinality even when an address repeats an identical
// JSON key. Parsing an address into Value first would collapse those keys.
struct Single<T>(String, T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Single<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> de::Visitor<'de> for Visitor<T> {
            type Value = Single<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object with exactly one key")
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let (key, value) = map
                    .next_entry()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                if map.next_key::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::invalid_length(2, &self));
                }
                Ok(Single(key, value))
            }
        }

        deserializer.deserialize_map(Visitor(PhantomData))
    }
}

#[cfg(test)]
mod tests;
