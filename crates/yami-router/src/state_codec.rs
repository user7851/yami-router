use std::{borrow::Cow, io::Write};

use serde::Serialize;
use serde_json::{Map, Value};

use super::shared_state::{EditError, Segment, SharedState, Snapshot};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CommandError {
    InvalidJson,
    InvalidCommand,
    ResourceExhausted,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum EditStatus {
    Ok,
    InvalidEdit,
    InvalidAddress,
    ProtectedPath,
    TypeConflict,
    NotFound,
    NoMatch,
}

impl From<EditError> for EditStatus {
    fn from(error: EditError) -> Self {
        match error {
            EditError::Protected => Self::ProtectedPath,
            EditError::IndexInDelete => Self::InvalidAddress,
            EditError::NotAnObject => Self::TypeConflict,
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum ReadResult<'a> {
    Ok {
        value: Cow<'a, Value>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        paths: Vec<Value>,
    },
    InvalidAddress,
    NotFound,
    NoMatch,
}

#[derive(Serialize)]
struct EditResult {
    status: EditStatus,
}

#[derive(Serialize)]
struct Response<T> {
    results: Vec<T>,
}

fn encode_results<T: Serialize>(results: Vec<T>) -> Vec<u8> {
    serde_json::to_vec(&Response { results }).expect("state results are JSON values")
}

pub(super) fn read(snapshot: &Snapshot, json: &[u8]) -> Result<Vec<u8>, CommandError> {
    let addresses = command_items(json, "addresses")?;
    Ok(encode_results(
        addresses
            .iter()
            .map(|address| read_one(snapshot, address))
            .collect(),
    ))
}

pub(super) fn read_into<W: Write>(
    snapshot: &Snapshot,
    json: &[u8],
    output: &mut W,
) -> Result<(), CommandError> {
    let addresses = command_items(json, "addresses")?;
    serde_json::to_writer(
        &mut *output,
        &Response {
            results: addresses
                .iter()
                .map(|address| read_one(snapshot, address))
                .collect::<Vec<_>>(),
        },
    )
    .map_err(|_| CommandError::ResourceExhausted)
}

fn read_one<'a>(snapshot: &'a Snapshot, selector: &'a Value) -> ReadResult<'a> {
    let Some(path) = address(selector) else {
        return ReadResult::InvalidAddress;
    };
    let mut matches = snapshot.read(&path);
    if !path.contains(&Segment::AnyKey) {
        return matches
            .first()
            .map_or(ReadResult::NotFound, |(_, value)| ReadResult::Ok {
                value: Cow::Borrowed(value),
                paths: Vec::new(),
            });
    }
    if matches.is_empty() {
        return ReadResult::NoMatch;
    }
    // At any wildcard position the concrete steps are all object keys. &str
    // orders them by UTF-8 bytes, independently of the JSON map's iteration order.
    matches.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
    let mut projection = Value::Null;
    let paths = matches
        .into_iter()
        .map(|(path, value)| {
            project(&mut projection, snapshot.root(), &path, value);
            encode_address(&path)
        })
        .collect();
    ReadResult::Ok {
        value: Cow::Owned(projection),
        paths,
    }
}

fn project(projection: &mut Value, source: &Value, path: &[Segment<'_>], value: &Value) {
    let Some((step, tail)) = path.split_first() else {
        *projection = value.clone();
        return;
    };
    match *step {
        Segment::Key(key) => {
            if projection.is_null() {
                *projection = Value::Object(Map::new());
            }
            let object = projection.as_object_mut().expect("matched object");
            let child = object.entry(key).or_insert(Value::Null);
            project(child, &source[key], tail, value);
        }
        Segment::Index(index) => {
            let array = source.as_array().expect("matched array");
            if projection.is_null() {
                *projection = Value::Array(vec![Value::Null; array.len()]);
            }
            project(&mut projection[index], &array[index], tail, value);
        }
        Segment::AnyKey => unreachable!("projection uses only concrete paths"),
    }
}

pub(super) fn write(state: &mut SharedState, json: &[u8]) -> Result<Vec<u8>, CommandError> {
    let mut edits = command_items(json, "edits")?;
    Ok(apply_edits(
        edits.iter_mut().map(|edit| {
            let object = edit.as_object_mut().ok_or(EditStatus::InvalidEdit)?;
            if object.len() != 2 || !object.contains_key("address") {
                return Err(EditStatus::InvalidEdit);
            }
            let value = object.remove("value").ok_or(EditStatus::InvalidEdit)?;
            let path = address(&object["address"]).ok_or(EditStatus::InvalidAddress)?;
            let keys = path
                .into_iter()
                .map(|step| match step {
                    Segment::Key(key) => Ok(key),
                    _ => Err(EditStatus::InvalidAddress),
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok((keys, value))
        }),
        |mut valid| {
            state
                .write_batch(
                    valid
                        .iter_mut()
                        .map(|(keys, value)| (keys.as_slice(), value.take())),
                )
                .into_iter()
                .map(|result| result.map_or_else(EditStatus::from, |()| EditStatus::Ok))
                .collect()
        },
    ))
}

pub(super) fn delete(state: &mut SharedState, json: &[u8]) -> Result<Vec<u8>, CommandError> {
    let edits = command_items(json, "edits")?;
    Ok(apply_edits(
        edits.iter().map(|edit| {
            let object = edit.as_object().ok_or(EditStatus::InvalidEdit)?;
            if object.len() != 1 {
                return Err(EditStatus::InvalidEdit);
            }
            let selector = object.get("address").ok_or(EditStatus::InvalidEdit)?;
            address(selector).ok_or(EditStatus::InvalidAddress)
        }),
        |valid| {
            state
                .delete_batch(valid.iter().map(Vec::as_slice))
                .into_iter()
                .zip(valid)
                .map(|(result, path)| match result {
                    Err(error) => error.into(),
                    Ok(0) if path.contains(&Segment::AnyKey) => EditStatus::NoMatch,
                    Ok(0) => EditStatus::NotFound,
                    Ok(_) => EditStatus::Ok,
                })
                .collect()
        },
    ))
}

fn apply_edits<T>(
    edits: impl Iterator<Item = Result<T, EditStatus>>,
    apply: impl FnOnce(Vec<T>) -> Vec<EditStatus>,
) -> Vec<u8> {
    let mut results = Vec::new();
    let mut valid = Vec::new();
    for edit in edits {
        let status = match edit {
            Ok(edit) => {
                valid.push(edit);
                EditStatus::Ok
            }
            Err(status) => status,
        };
        results.push(EditResult { status });
    }
    let pending = results
        .iter_mut()
        .filter(|result| result.status == EditStatus::Ok);
    for (result, status) in pending.zip(apply(valid)) {
        result.status = status;
    }
    encode_results(results)
}

fn address(selector: &Value) -> Option<Vec<Segment<'_>>> {
    parse_address(selector, |_, segment| segment)
}

pub(super) fn parse_address<'a, T>(
    mut selector: &'a Value,
    mut parse_step: impl FnMut(&'a str, Segment<'a>) -> T,
) -> Option<Vec<T>> {
    let mut path = Vec::new();
    loop {
        if selector == &Value::Bool(true) {
            return Some(path);
        }
        let object = selector.as_object()?;
        if object.len() != 1 {
            return None;
        }
        let (step, tail) = object.iter().next()?;
        path.push(parse_step(step, decode_step(step)?));
        selector = tail;
    }
}

fn decode_step(step: &str) -> Option<Segment<'_>> {
    if step == "*" {
        return Some(Segment::AnyKey);
    }
    if let Some(key) = step.strip_prefix('~') {
        return (key == "*" || key.starts_with(['#', '~'])).then_some(Segment::Key(key));
    }
    if let Some(index) = step.strip_prefix('#') {
        if index.is_empty()
            || (index.starts_with('0') && index != "0")
            || !index.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        // No array can have index usize::MAX. Keep overflow an index so that
        // it is still rejected in edits and never mistaken for an object key.
        return Some(Segment::Index(index.parse().unwrap_or(usize::MAX)));
    }
    Some(Segment::Key(step))
}

fn encode_address(path: &[Segment<'_>]) -> Value {
    path.iter().rev().fold(Value::Bool(true), |tail, step| {
        let step = match step {
            Segment::Key(key) if *key == "*" || key.starts_with(['#', '~']) => format!("~{key}"),
            Segment::Key(key) => (*key).to_owned(),
            Segment::Index(index) => format!("#{index}"),
            Segment::AnyKey => unreachable!("output paths are concrete"),
        };
        Value::Object(Map::from_iter([(step, tail)]))
    })
}

fn command_items(json: &[u8], field: &str) -> Result<Vec<Value>, CommandError> {
    if let Value::Object(mut object) = decode_json(json)?
        && object.len() == 1
        && let Some(Value::Array(items)) = object.remove(field)
        && !items.is_empty()
    {
        return Ok(items);
    }
    Err(CommandError::InvalidCommand)
}

pub(super) fn decode_json(json: &[u8]) -> Result<Value, CommandError> {
    let mut parser = StrictJson(json);
    let document = parser.value(0)?;
    if parser.peek().is_some() {
        return Err(CommandError::InvalidJson);
    }
    Ok(document)
}

// Decode containers explicitly to check duplicate *decoded* keys. Only scalar
// tokens go through serde_json's Value deserializer: with arbitrary_precision
// it can otherwise mistake a real object for its internal number envelope.
struct StrictJson<'a>(&'a [u8]);

impl StrictJson<'_> {
    fn peek(&mut self) -> Option<u8> {
        while matches!(self.0.first(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.0 = &self.0[1..];
        }
        self.0.first().copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.0 = &self.0[1..];
            return true;
        }
        false
    }

    fn expect(&mut self, byte: u8) -> Result<(), CommandError> {
        self.eat(byte)
            .then_some(())
            .ok_or(CommandError::InvalidJson)
    }

    fn scalar<T: serde::de::DeserializeOwned>(&mut self) -> Result<T, CommandError> {
        let mut stream = serde_json::Deserializer::from_slice(self.0).into_iter();
        let value = stream
            .next()
            .ok_or(CommandError::InvalidJson)?
            .map_err(|_| CommandError::InvalidJson)?;
        self.0 = &self.0[stream.byte_offset()..];
        Ok(value)
    }

    fn value(&mut self, depth: usize) -> Result<Value, CommandError> {
        let token = self.peek();
        if depth == 127 && matches!(token, Some(b'{' | b'[')) {
            return Err(CommandError::ResourceExhausted);
        }
        match token {
            Some(b'{') => self.object(depth + 1),
            Some(b'[') => self.array(depth + 1),
            _ => self.scalar(),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, CommandError> {
        self.expect(b'{')?;
        let mut object = Map::new();
        if !self.eat(b'}') {
            loop {
                if self.peek() != Some(b'"') {
                    return Err(CommandError::InvalidJson);
                }
                let key: String = self.scalar()?;
                let serde_json::map::Entry::Vacant(entry) = object.entry(key) else {
                    return Err(CommandError::InvalidJson);
                };
                self.expect(b':')?;
                entry.insert(self.value(depth)?);
                if self.eat(b'}') {
                    break;
                }
                self.expect(b',')?;
            }
        }
        Ok(Value::Object(object))
    }

    fn array(&mut self, depth: usize) -> Result<Value, CommandError> {
        self.expect(b'[')?;
        let mut array = Vec::new();
        if !self.eat(b']') {
            loop {
                array.push(self.value(depth)?);
                if self.eat(b']') {
                    break;
                }
                self.expect(b',')?;
            }
        }
        Ok(Value::Array(array))
    }
}

#[cfg(test)]
mod tests;
