use std::{
    collections::{BTreeMap, btree_map::Entry},
    sync::Arc,
};

use serde_json::{Map, Value};

use super::{
    shared_state::Segment,
    state_codec::{CommandError, decode_json, parse_address},
};

/// Clones identify one connection, even after its name is reused.
#[derive(Clone, Debug)]
pub(super) struct Session(Arc<str>);

impl Session {
    pub(super) fn participant(&self) -> &str {
        &self.0
    }

    pub(super) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

pub(super) enum Change<'a> {
    Add(&'a [u8]),
    Remove(&'a [u8]),
    Replace { old: &'a [u8], new: &'a [u8] },
}

pub(super) struct PreparedChange(PreparedOperation);

impl PreparedChange {
    pub(super) fn incoming_selector(&self) -> Option<&Value> {
        match &self.0 {
            PreparedOperation::Add(selector) | PreparedOperation::Replace { new: selector, .. } => {
                Some(&selector.document)
            }
            PreparedOperation::Remove(_) => None,
        }
    }
}

enum PreparedOperation {
    Add(Selector),
    Remove(Vec<String>),
    Replace { old: Vec<String>, new: Selector },
}

impl Change<'_> {
    pub(super) fn prepare(self) -> Result<PreparedChange, ChangeError> {
        Ok(PreparedChange(match self {
            Self::Add(json) => PreparedOperation::Add(decode_selector(json)?),
            Self::Remove(json) => PreparedOperation::Remove(decode_selector(json)?.address),
            Self::Replace { old, new } => PreparedOperation::Replace {
                old: decode_selector(old)?.address,
                new: decode_selector(new)?,
            },
        }))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ChangeStatus {
    Ok,
    NoChange,
    NotFound,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ChangeError {
    InactiveSession,
    InvalidAddress,
    Document(CommandError),
}

#[cfg(test)]
#[derive(Debug)]
pub(super) struct Publication<'a> {
    pub(super) json: &'a [u8],
    pub(super) recipients: Vec<Session>,
}

/// The owner serializes operations and can project the mirror in the same
/// transition. Recipient handles retain the identity selected by routing.
#[derive(Clone, Default)]
pub(super) struct Routing {
    active: BTreeMap<Arc<str>, Subscriptions>,
}

#[derive(Clone, Default)]
struct Subscriptions {
    // Order and equality use the decoded JSON step strings, not the matching
    // representation (which collapses indices too large for usize).
    selectors: Arc<BTreeMap<Vec<String>, Vec<MatchStep>>>,
}

#[derive(Clone)]
enum MatchStep {
    Key(String),
    AnyKey,
    Index(usize),
}

impl From<Segment<'_>> for MatchStep {
    fn from(step: Segment<'_>) -> Self {
        match step {
            Segment::Key(key) => Self::Key(key.to_owned()),
            Segment::AnyKey => Self::AnyKey,
            Segment::Index(index) => Self::Index(index),
        }
    }
}

struct Selector {
    document: Value,
    address: Vec<String>,
    path: Vec<MatchStep>,
}

fn decode_selector(json: &[u8]) -> Result<Selector, ChangeError> {
    let selector = decode_json(json).map_err(ChangeError::Document)?;
    let steps = parse_address(&selector, |encoded, step| {
        (encoded.to_owned(), MatchStep::from(step))
    })
    .ok_or(ChangeError::InvalidAddress)?;
    let (address, path) = steps.into_iter().unzip();
    Ok(Selector {
        document: selector,
        address,
        path,
    })
}

impl Routing {
    /// Registers a name only when it has no active connection.
    pub(super) fn connect(&mut self, participant: &str) -> Option<Session> {
        let name: Arc<str> = Arc::from(participant);
        if self.active.contains_key(&name) {
            return None;
        }
        self.active
            .insert(Arc::clone(&name), Subscriptions::default());
        Some(Session(name))
    }

    pub(super) fn disconnect(&mut self, session: &Session) -> bool {
        if !self.is_active(session) {
            return false;
        }
        self.active.remove(session.participant());
        true
    }

    fn is_active(&self, session: &Session) -> bool {
        self.active
            .get_key_value(session.participant())
            .is_some_and(|(name, _)| Arc::ptr_eq(name, &session.0))
    }

    #[cfg(test)]
    pub(super) fn change(
        &mut self,
        session: &Session,
        change: Change<'_>,
    ) -> Result<ChangeStatus, ChangeError> {
        if !self.is_active(session) {
            return Err(ChangeError::InactiveSession);
        }
        self.apply(session, change.prepare()?)
    }

    pub(super) fn apply(
        &mut self,
        session: &Session,
        change: PreparedChange,
    ) -> Result<ChangeStatus, ChangeError> {
        if !self.is_active(session) {
            return Err(ChangeError::InactiveSession);
        }
        let selectors = &mut self
            .active
            .get_mut(session.participant())
            .unwrap()
            .selectors;
        let selectors = Arc::make_mut(selectors);
        Ok(match change.0 {
            PreparedOperation::Add(Selector { address, path, .. }) => {
                if let Entry::Vacant(entry) = selectors.entry(address) {
                    entry.insert(path);
                    ChangeStatus::Ok
                } else {
                    ChangeStatus::NoChange
                }
            }
            PreparedOperation::Remove(address) => {
                if selectors.remove(&address).is_some() {
                    ChangeStatus::Ok
                } else {
                    ChangeStatus::NotFound
                }
            }
            PreparedOperation::Replace {
                old,
                new: Selector {
                    address: new, path, ..
                },
            } => {
                if !selectors.contains_key(&old) {
                    ChangeStatus::NotFound
                } else if old == new {
                    ChangeStatus::NoChange
                } else {
                    selectors.remove(&old);
                    selectors.entry(new).or_insert(path);
                    ChangeStatus::Ok
                }
            }
        })
    }

    #[cfg(test)]
    pub(super) fn route<'a>(&self, json: &'a [u8]) -> Result<Publication<'a>, CommandError> {
        let document = decode_json(json)?;
        Ok(Publication {
            json,
            recipients: self.recipients(&document),
        })
    }

    pub(super) fn recipients(&self, document: &Value) -> Vec<Session> {
        self.active
            .iter()
            .filter(|(_, subscriptions)| {
                subscriptions
                    .selectors
                    .values()
                    .any(|path| matches_path(document, path))
            })
            .map(|(name, _)| Session(Arc::clone(name)))
            .collect()
    }

    /// The value projected at `router.subscriptions` in the owner's snapshot.
    pub(super) fn subscriptions(&self) -> Value {
        Value::Object(
            self.active
                .iter()
                .filter(|(_, subscriptions)| !subscriptions.selectors.is_empty())
                .map(|(name, subscriptions)| {
                    let addresses = subscriptions.selectors.keys().map(|path| {
                        path.iter().rev().fold(Value::Bool(true), |tail, step| {
                            Value::Object(Map::from_iter([(step.clone(), tail)]))
                        })
                    });
                    (name.to_string(), Value::Array(addresses.collect()))
                })
                .collect(),
        )
    }
}

fn matches_path(value: &Value, path: &[MatchStep]) -> bool {
    let Some((step, tail)) = path.split_first() else {
        return true;
    };
    match step {
        MatchStep::Key(key) => value
            .get(key)
            .is_some_and(|child| matches_path(child, tail)),
        MatchStep::AnyKey => value
            .as_object()
            .is_some_and(|object| object.values().any(|child| matches_path(child, tail))),
        MatchStep::Index(index) => value
            .get(*index)
            .is_some_and(|child| matches_path(child, tail)),
    }
}

#[cfg(test)]
mod tests;
