use serde::de::{Deserialize, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde::Deserializer;
use serde_json::{Number, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

pub const PROFILE_ID: &str = "router-json-schema-1";
const SCHEMA_LIMIT: usize = 1 << 20;
const PAYLOAD_LIMIT: usize = 8 << 20;
const SCHEMA_DEPTH: usize = 64;
const PAYLOAD_DEPTH: usize = 64;
const VALIDATION_BUDGET: u64 = 10_000_000;

#[derive(Clone, Debug)]
pub struct Limits {
    pub schema_bytes: usize,
    pub payload_bytes: usize,
    pub schema_depth: usize,
    pub payload_depth: usize,
    pub schema_nodes: usize,
    pub validation_work: u64,
    pub deadline: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            schema_bytes: SCHEMA_LIMIT,
            payload_bytes: PAYLOAD_LIMIT,
            schema_depth: SCHEMA_DEPTH,
            payload_depth: PAYLOAD_DEPTH,
            schema_nodes: 100_000,
            validation_work: VALIDATION_BUDGET,
            deadline: Duration::from_millis(100),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorClass {
    Syntax,
    InvalidSchema,
    InvalidPayload,
    ResourceExhausted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationError {
    pub class: ErrorClass,
    pub code: &'static str,
    pub path: String,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}", self.code, self.path)
    }
}

impl std::error::Error for ValidationError {}

fn error(class: ErrorClass, code: &'static str, path: impl Into<String>) -> ValidationError {
    ValidationError {
        class,
        code,
        path: path.into(),
    }
}

struct StrictValue;

impl<'de> DeserializeSeed<'de> for StrictValue {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(StrictVisitor)
    }
}

struct StrictVisitor;
impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("strict JSON value")
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Value, E> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite number"))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut values = serde_json::Map::new();
        while let Some((key, value)) = map.next_entry_seed(KeySeed, StrictValue)? {
            if values.contains_key(&key) {
                return Err(serde::de::Error::custom("duplicate object member"));
            }
            values.insert(key, value);
        }
        Ok(Value::Object(values))
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }
    fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E: serde::de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = seq.next_element_seed(StrictValue)? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }
}
struct KeySeed;
impl<'de> DeserializeSeed<'de> for KeySeed {
    type Value = String;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<String, D::Error> {
        String::deserialize(deserializer)
    }
}

pub fn parse_json(
    bytes: &[u8],
    max_bytes: usize,
    max_depth: usize,
) -> Result<Value, ValidationError> {
    parse_json_inner(bytes, max_bytes, max_depth, None, None)
}

#[cfg(test)]
fn parse_json_with_budget(
    bytes: &[u8],
    max_bytes: usize,
    max_depth: usize,
    work: &mut u64,
) -> Result<Value, ValidationError> {
    parse_json_inner(bytes, max_bytes, max_depth, Some(work), None)
}

fn parse_json_with_budget_and_deadline(
    bytes: &[u8],
    max_bytes: usize,
    max_depth: usize,
    work: &mut u64,
    deadline: Instant,
) -> Result<Value, ValidationError> {
    parse_json_inner(bytes, max_bytes, max_depth, Some(work), Some(deadline))
}

fn parse_json_inner(
    bytes: &[u8],
    max_bytes: usize,
    max_depth: usize,
    mut work: Option<&mut u64>,
    deadline: Option<Instant>,
) -> Result<Value, ValidationError> {
    if bytes.len() > max_bytes {
        return Err(error(ErrorClass::ResourceExhausted, "byte_limit", ""));
    }
    let input =
        std::str::from_utf8(bytes).map_err(|_| error(ErrorClass::Syntax, "invalid_utf8", ""))?;
    let numeric_bytes = number_token_bytes(input, deadline)?;
    if let Some(deadline) = deadline {
        check_deadline(deadline, "")?;
    }
    if let Some(budget) = work.as_mut() {
        charge(budget, bytes.len() as u64)?;
        charge(budget, numeric_bytes as u64)?;
    }
    let (rewritten, numbers) = quote_number_tokens(input, deadline)?;
    if let Some(deadline) = deadline {
        check_deadline(deadline, "")?;
    }
    let mut deserializer = serde_json::Deserializer::from_str(&rewritten);
    let mut value = StrictValue
        .deserialize(&mut deserializer)
        .map_err(|e| error(ErrorClass::Syntax, "invalid_json", e.to_string()))?;
    if let Some(deadline) = deadline {
        check_deadline(deadline, "")?;
    }
    if let Some(budget) = work {
        if let Some(deadline) = deadline {
            charge_value_with_deadline(&value, budget, deadline)?;
        } else {
            charge_value(&value, budget)?;
        }
    }
    if let Some(deadline) = deadline {
        check_deadline(deadline, "")?;
    }
    deserializer
        .end()
        .map_err(|e| error(ErrorClass::Syntax, "trailing_data", e.to_string()))?;
    restore_numbers(&mut value, &numbers, deadline)?;
    check_depth(
        &value,
        max_depth,
        0,
        ErrorClass::ResourceExhausted,
        deadline,
    )?;
    Ok(value)
}

fn number_token_bytes(input: &str, deadline: Option<Instant>) -> Result<usize, ValidationError> {
    let mut total = 0usize;
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;
    let bytes = input.as_bytes();
    while index < bytes.len() {
        if index % 4096 == 0 {
            if let Some(deadline) = deadline {
                check_deadline(deadline, "")?;
            }
        }
        let byte = bytes[index];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            index += 1;
            continue;
        }
        if byte == b'-' || byte.is_ascii_digit() {
            let start = index;
            while index < bytes.len()
                && matches!(bytes[index], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
            {
                index += 1;
            }
            let token = &input[start..index];
            if serde_json::from_str::<Number>(token).is_ok() {
                total = total.saturating_add(token.len());
            }
        } else {
            index += 1;
        }
    }
    Ok(total)
}

fn quote_number_tokens(
    input: &str,
    deadline: Option<Instant>,
) -> Result<(String, Vec<(String, String)>), ValidationError> {
    let mut output = String::with_capacity(input.len());
    let mut numbers = Vec::new();
    let bytes = input.as_bytes();
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        if index % 4096 == 0 {
            if let Some(deadline) = deadline {
                check_deadline(deadline, "")?;
            }
        }
        let byte = bytes[index];
        if in_string {
            let ch = input[index..].chars().next().expect("valid UTF-8");
            output.push(ch);
            index += ch.len_utf8();
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if byte == b'"' {
            in_string = true;
            output.push('"');
            index += 1;
            continue;
        }
        if byte == b'-' || byte.is_ascii_digit() {
            let start = index;
            while index < bytes.len()
                && matches!(bytes[index], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
            {
                index += 1;
            }
            let raw = &input[start..index];
            let number = serde_json::from_str::<Number>(raw);
            if number.is_ok() {
                let binary64 = validate_binary64_token(raw)?;
                let normalized = if binary64 == 0.0 {
                    "0".to_owned()
                } else {
                    binary64.to_string()
                };
                let mut marker = format!("$router-json-schema-number-{}", numbers.len());
                while input.contains(&marker) || numbers.iter().any(|(key, _)| key == &marker) {
                    marker.push('_');
                }
                numbers.push((marker.clone(), normalized));
                output.push_str(&serde_json::to_string(&marker).expect("string serializes"));
            } else {
                output.push_str(raw);
            }
            continue;
        }
        let ch = input[index..].chars().next().expect("valid UTF-8");
        output.push(ch);
        index += ch.len_utf8();
    }
    Ok((output, numbers))
}

fn validate_binary64_token(token: &str) -> Result<f64, ValidationError> {
    let exponent_text = token.split_once(['e', 'E']).map(|(_, exponent)| exponent);
    let exponent = exponent_text
        .map(|text| {
            let digits = text.trim_start_matches(['+', '-']).trim_start_matches('0');
            if digits.is_empty() {
                return 0;
            }
            if digits.len() > 5 {
                return 10_001;
            }
            digits.parse::<i32>().unwrap_or(10_001) * if text.starts_with('-') { -1 } else { 1 }
        })
        .unwrap_or(0);
    let value = token
        .parse::<f64>()
        .map_err(|_| error(ErrorClass::Syntax, "invalid_number", ""))?;
    if !value.is_finite() {
        return Err(error(ErrorClass::Syntax, "numeric_non_finite", ""));
    }
    let mantissa = token
        .split_once(['e', 'E'])
        .map_or(token, |(mantissa, _)| mantissa);
    if value == 0.0 && mantissa.bytes().any(|byte| matches!(byte, b'1'..=b'9')) {
        return Err(error(ErrorClass::Syntax, "numeric_underflow", ""));
    }
    if exponent.unsigned_abs() > 10_000 {
        return Err(error(ErrorClass::Syntax, "numeric_exponent_limit", ""));
    }
    if value.fract() == 0.0 && value.abs() > 9_007_199_254_740_991.0 {
        return Err(error(ErrorClass::Syntax, "numeric_unsafe_integer", ""));
    }
    Ok(value)
}

struct WorkBudget {
    remaining: u64,
    deadline: Instant,
}

impl WorkBudget {
    fn new(work: u64, duration: Duration) -> Result<Self, ValidationError> {
        let now = Instant::now();
        let deadline = now.checked_add(duration).unwrap_or(now);
        let budget = Self {
            remaining: work,
            deadline,
        };
        budget.check("")?;
        Ok(budget)
    }

    fn check(&self, path: &str) -> Result<(), ValidationError> {
        check_deadline(self.deadline, path)
    }
}

fn check_deadline(deadline: Instant, path: &str) -> Result<(), ValidationError> {
    if Instant::now() >= deadline {
        return Err(error(
            ErrorClass::ResourceExhausted,
            "validation_deadline",
            path,
        ));
    }
    Ok(())
}

fn charge(work: &mut u64, amount: u64) -> Result<(), ValidationError> {
    *work = work
        .checked_sub(amount)
        .ok_or_else(|| error(ErrorClass::ResourceExhausted, "validation_work_limit", ""))?;
    Ok(())
}

fn charge_with_deadline(
    work: &mut u64,
    amount: u64,
    deadline: Instant,
) -> Result<(), ValidationError> {
    check_deadline(deadline, "")?;
    charge(work, amount)?;
    check_deadline(deadline, "")
}

fn canonicalize_charged(
    value: &Value,
    work: &mut u64,
    deadline: Instant,
) -> Result<Vec<u8>, ValidationError> {
    fn charge_strings(
        value: &Value,
        work: &mut u64,
        deadline: Instant,
    ) -> Result<(), ValidationError> {
        charge_with_deadline(work, 1, deadline)?;
        match value {
            Value::String(_) => Ok(()),
            Value::Array(values) => {
                for child in values {
                    charge_strings(child, work, deadline)?;
                }
                Ok(())
            }
            Value::Object(values) => {
                for (key, child) in values {
                    charge_with_deadline(work, key.len() as u64, deadline)?;
                    charge_strings(child, work, deadline)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn charge_reference_bytes(
        value: &Value,
        work: &mut u64,
        deadline: Instant,
    ) -> Result<(), ValidationError> {
        match value {
            Value::String(text) => {
                if text.starts_with('#') {
                    charge_with_deadline(work, text.len() as u64, deadline)?;
                }
            }
            Value::Array(values) => {
                for child in values {
                    charge_reference_bytes(child, work, deadline)?;
                }
            }
            Value::Object(values) => {
                for child in values.values() {
                    charge_reference_bytes(child, work, deadline)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    charge_strings(value, work, deadline)?;
    charge_reference_bytes(value, work, deadline)?;
    let canonical = serde_json_canonicalizer::to_vec(value)
        .map_err(|_| error(ErrorClass::InvalidSchema, "canonicalization_failed", ""))?;
    charge_with_deadline(work, canonical.len() as u64, deadline)?;
    Ok(canonical)
}

fn charge_value(value: &Value, work: &mut u64) -> Result<(), ValidationError> {
    charge(work, 1)?;
    charge_value_inner(value, work)
}

fn charge_value_inner(value: &Value, work: &mut u64) -> Result<(), ValidationError> {
    match value {
        Value::Array(values) => {
            charge(work, values.len() as u64)?;
            for child in values {
                charge_value(child, work)?;
            }
        }
        Value::Object(values) => {
            charge(work, values.len() as u64)?;
            for (key, child) in values {
                charge(work, key.len() as u64)?;
                charge_value(child, work)?;
            }
        }
        Value::String(text) => charge(work, text.len() as u64)?,
        _ => {}
    }
    Ok(())
}

fn charge_value_with_deadline(
    value: &Value,
    work: &mut u64,
    deadline: Instant,
) -> Result<(), ValidationError> {
    charge_with_deadline(work, 1, deadline)?;
    match value {
        Value::Array(values) => {
            charge_with_deadline(work, values.len() as u64, deadline)?;
            for child in values {
                charge_value_with_deadline(child, work, deadline)?;
            }
        }
        Value::Object(values) => {
            charge_with_deadline(work, values.len() as u64, deadline)?;
            for (key, child) in values {
                charge_with_deadline(work, key.len() as u64, deadline)?;
                charge_value_with_deadline(child, work, deadline)?;
            }
        }
        Value::String(text) => charge_with_deadline(work, text.len() as u64, deadline)?,
        _ => {}
    }
    Ok(())
}

fn restore_numbers(
    value: &mut Value,
    numbers: &[(String, String)],
    deadline: Option<Instant>,
) -> Result<(), ValidationError> {
    if let Some(deadline) = deadline {
        check_deadline(deadline, "")?;
    }
    match value {
        Value::Array(values) => {
            for child in values {
                restore_numbers(child, numbers, deadline)?;
            }
        }
        Value::Object(values) => {
            for child in values.values_mut() {
                restore_numbers(child, numbers, deadline)?;
            }
        }
        Value::String(text) => {
            if let Some((_, raw)) = numbers.iter().find(|(marker, _)| marker == text) {
                *value = Value::Number(serde_json::from_str(raw).expect("number token validated"));
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_depth(
    value: &Value,
    max: usize,
    depth: usize,
    class: ErrorClass,
    deadline: Option<Instant>,
) -> Result<(), ValidationError> {
    if let Some(deadline) = deadline {
        check_deadline(deadline, "")?;
    }
    match value {
        Value::Array(a) => {
            if depth >= max {
                return Err(error(class, "depth_limit", ""));
            }
            for v in a {
                check_depth(v, max, depth + 1, class.clone(), deadline)?;
            }
        }
        Value::Object(o) => {
            if depth >= max {
                return Err(error(class, "depth_limit", ""));
            }
            for v in o.values() {
                check_depth(v, max, depth + 1, class.clone(), deadline)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct CompiledSchema {
    pub schema_id: Arc<str>,
    pub profile: Arc<str>,
    pub digest: [u8; 32],
    root: Arc<Node>,
    references: Arc<BTreeMap<String, Node>>,
}
#[derive(Clone, Debug)]
enum SchemaType {
    Object,
    Array,
    String,
    Integer,
    Number,
    Boolean,
    Null,
}
#[derive(Clone, Debug)]
enum Node {
    Ref(String),
    Typed(SchemaType, Constraints),
}
#[derive(Clone, Debug, Default)]
struct Constraints {
    enum_values: Option<Vec<Value>>,
    const_value: Option<Value>,
    properties: BTreeMap<String, Node>,
    required: HashSet<String>,
    additional: Additional,
    items: Option<Box<Node>>,
    min: Option<u64>,
    max: Option<u64>,
    unique: bool,
    numeric: Vec<(String, Number)>,
}
#[derive(Clone, Debug, Default)]
enum Additional {
    #[default]
    Missing,
    Allow,
    Deny,
    Schema(Box<Node>),
}

impl CompiledSchema {
    pub fn compile(
        schema_id: impl Into<Arc<str>>,
        schema_bytes: &[u8],
        limits: &Limits,
    ) -> Result<Self, ValidationError> {
        let timer = WorkBudget::new(limits.validation_work, limits.deadline)?;
        let mut compile_work = timer.remaining;
        let document = parse_json_with_budget_and_deadline(
            schema_bytes,
            limits.schema_bytes,
            limits.schema_depth,
            &mut compile_work,
            timer.deadline,
        )?;
        if !document.is_object() {
            return Err(error(ErrorClass::InvalidSchema, "root_not_object", ""));
        }
        if document.get("$schema").and_then(Value::as_str)
            != Some("https://json-schema.org/draft/2020-12/schema")
        {
            return Err(error(
                ErrorClass::InvalidSchema,
                "unsupported_dialect",
                "/$schema",
            ));
        }
        let canonical = canonicalize_charged(&document, &mut compile_work, timer.deadline)?;
        let digest: [u8; 32] = Sha256::digest(canonical).into();
        let mut count = 0;
        let mut compiled_nodes = HashSet::new();
        let root = compile_node(
            &document,
            &document,
            "",
            limits,
            &mut count,
            &mut compile_work,
            Some(timer.deadline),
        )?;
        collect_schema_node_addresses(
            &document,
            &mut compiled_nodes,
            &mut compile_work,
            timer.deadline,
        )?;
        let mut references = BTreeMap::new();
        compile_references(
            &document,
            &document,
            "",
            limits,
            &mut compile_work,
            &mut count,
            &mut compiled_nodes,
            &mut references,
            &mut HashSet::new(),
            0,
            timer.deadline,
        )?;
        detect_cycles(&document, &mut compile_work, timer.deadline)?;
        timer.check("")?;
        Ok(Self {
            schema_id: schema_id.into(),
            profile: Arc::from(PROFILE_ID),
            digest,
            root: Arc::new(root),
            references: Arc::new(references),
        })
    }
    pub fn validate(&self, payload: &[u8], limits: &Limits) -> Result<Value, ValidationError> {
        let timer = WorkBudget::new(limits.validation_work, limits.deadline)?;
        let mut work = timer.remaining;
        let value = parse_json_with_budget_and_deadline(
            payload,
            limits.payload_bytes,
            limits.payload_depth,
            &mut work,
            timer.deadline,
        )?;
        validate_node(
            &self.root,
            &self.references,
            &value,
            "",
            &mut work,
            Some(timer.deadline),
        )?;
        timer.check("")?;
        Ok(value)
    }
}

#[allow(clippy::too_many_arguments)]
fn compile_references(
    schema: &Value,
    document: &Value,
    path: &str,
    limits: &Limits,
    work: &mut u64,
    count: &mut usize,
    compiled_nodes: &mut HashSet<usize>,
    references: &mut BTreeMap<String, Node>,
    visited_references: &mut HashSet<String>,
    depth: usize,
    deadline: Instant,
) -> Result<(), ValidationError> {
    check_deadline(deadline, path)?;
    if depth > limits.schema_depth {
        return Err(error(ErrorClass::ResourceExhausted, "depth_limit", path));
    }
    let Some(object) = schema.as_object() else {
        return Ok(());
    };
    if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
        if visited_references.insert(reference.to_owned()) {
            let target = resolve_pointer(document, reference)
                .ok_or_else(|| error(ErrorClass::InvalidSchema, "unresolved_ref", path))?;
            let node = compile_node(
                target,
                document,
                reference,
                limits,
                &mut 0,
                work,
                Some(deadline),
            )?;
            let new_nodes = collect_schema_node_addresses(target, compiled_nodes, work, deadline)?;
            *count = count
                .checked_add(new_nodes)
                .ok_or_else(|| error(ErrorClass::ResourceExhausted, "schema_node_limit", path))?;
            if *count > limits.schema_nodes {
                return Err(error(
                    ErrorClass::ResourceExhausted,
                    "schema_node_limit",
                    path,
                ));
            }
            references.insert(reference.to_owned(), node);
            compile_references(
                target,
                document,
                reference,
                limits,
                work,
                count,
                compiled_nodes,
                references,
                visited_references,
                depth + 1,
                deadline,
            )?;
        }
    }
    if let Some(definitions) = object.get("$defs").and_then(Value::as_object) {
        for (name, child) in definitions {
            compile_references(
                child,
                document,
                &format!("{}/$defs/{}", path, escape(name)),
                limits,
                work,
                count,
                compiled_nodes,
                references,
                visited_references,
                depth + 1,
                deadline,
            )?;
        }
    }
    if let Some(properties) = object.get("properties").and_then(Value::as_object) {
        for (name, child) in properties {
            compile_references(
                child,
                document,
                &format!("{}/properties/{}", path, escape(name)),
                limits,
                work,
                count,
                compiled_nodes,
                references,
                visited_references,
                depth + 1,
                deadline,
            )?;
        }
    }
    for keyword in ["items", "additionalProperties"] {
        if let Some(child) = object.get(keyword).filter(|child| child.is_object()) {
            compile_references(
                child,
                document,
                &format!("{}/{}", path, keyword),
                limits,
                work,
                count,
                compiled_nodes,
                references,
                visited_references,
                depth + 1,
                deadline,
            )?;
        }
    }
    Ok(())
}

fn collect_schema_node_addresses(
    value: &Value,
    nodes: &mut HashSet<usize>,
    work: &mut u64,
    deadline: Instant,
) -> Result<usize, ValidationError> {
    charge_with_deadline(work, 1, deadline)?;
    let mut added = 0;
    if let Some(object) = value.as_object() {
        if (object.contains_key("type") || object.contains_key("$ref"))
            && nodes.insert(value as *const Value as usize)
        {
            added += 1;
        }
        for (key, child) in object {
            charge_with_deadline(work, key.len() as u64, deadline)?;
            if key == "$defs" || key == "properties" {
                if let Some(children) = child.as_object() {
                    for schema in children.values() {
                        added += collect_schema_node_addresses(schema, nodes, work, deadline)?;
                    }
                }
            } else if (key == "items" || key == "additionalProperties") && child.is_object() {
                added += collect_schema_node_addresses(child, nodes, work, deadline)?;
            }
        }
    }
    Ok(added)
}

fn compile_node(
    v: &Value,
    document: &Value,
    path: &str,
    limits: &Limits,
    count: &mut usize,
    work: &mut u64,
    deadline: Option<Instant>,
) -> Result<Node, ValidationError> {
    if let Some(deadline) = deadline {
        check_deadline(deadline, path)?;
    }
    let obj = v
        .as_object()
        .ok_or_else(|| error(ErrorClass::InvalidSchema, "schema_not_object", path))?;
    *count += 1;
    charge(work, 1)?;
    if *count > limits.schema_nodes {
        return Err(error(
            ErrorClass::ResourceExhausted,
            "schema_node_limit",
            path,
        ));
    }
    if !path.is_empty() && obj.contains_key("$schema") {
        return Err(error(
            ErrorClass::InvalidSchema,
            "unknown_keyword",
            format!("{}/$schema", path),
        ));
    }
    let has_type = obj.contains_key("type");
    let has_ref = obj.contains_key("$ref");
    if has_type == has_ref {
        return Err(error(
            ErrorClass::InvalidSchema,
            "type_or_ref_required",
            path,
        ));
    }
    let allowed: HashSet<&str> = [
        "type",
        "$ref",
        "$schema",
        "title",
        "description",
        "$defs",
        "enum",
        "const",
        "properties",
        "required",
        "additionalProperties",
        "minProperties",
        "maxProperties",
        "items",
        "minItems",
        "maxItems",
        "uniqueItems",
        "minLength",
        "maxLength",
        "minimum",
        "maximum",
        "exclusiveMinimum",
        "exclusiveMaximum",
    ]
    .into_iter()
    .collect();
    if let Some(k) = obj.keys().find(|k| !allowed.contains(k.as_str())) {
        return Err(error(
            ErrorClass::InvalidSchema,
            "unknown_keyword",
            format!("{}/{}", path, escape(k)),
        ));
    }
    for annotation in ["title", "description"] {
        if obj.get(annotation).is_some_and(|value| !value.is_string()) {
            return Err(error(
                ErrorClass::InvalidSchema,
                "annotation_not_string",
                format!("{}/{}", path, annotation),
            ));
        }
    }
    if let Some(r) = obj.get("$ref") {
        if has_type {
            return Err(error(
                ErrorClass::InvalidSchema,
                "type_or_ref_required",
                path,
            ));
        }
        if obj
            .keys()
            .any(|k| !["$ref", "$schema", "title", "description"].contains(&k.as_str()))
        {
            return Err(error(ErrorClass::InvalidSchema, "ref_siblings", path));
        }
        let reference = r
            .as_str()
            .ok_or_else(|| error(ErrorClass::InvalidSchema, "ref_not_string", path))?;
        let target = resolve_pointer(document, reference)
            .ok_or_else(|| error(ErrorClass::InvalidSchema, "unresolved_ref", path))?;
        let target = target
            .as_object()
            .ok_or_else(|| error(ErrorClass::InvalidSchema, "ref_target_not_schema", path))?;
        if target.contains_key("type") == target.contains_key("$ref") {
            return Err(error(
                ErrorClass::InvalidSchema,
                "ref_target_not_schema",
                path,
            ));
        }
        return Ok(Node::Ref(reference.to_owned()));
    }
    let ty = match obj.get("type").and_then(Value::as_str) {
        Some("object") => SchemaType::Object,
        Some("array") => SchemaType::Array,
        Some("string") => SchemaType::String,
        Some("integer") => SchemaType::Integer,
        Some("number") => SchemaType::Number,
        Some("boolean") => SchemaType::Boolean,
        Some("null") => SchemaType::Null,
        _ => return Err(error(ErrorClass::InvalidSchema, "invalid_type", path)),
    };
    if let Some(definitions) = obj.get("$defs") {
        let definitions = definitions.as_object().ok_or_else(|| {
            error(
                ErrorClass::InvalidSchema,
                "defs_not_object",
                format!("{}/$defs", path),
            )
        })?;
        for (name, definition) in definitions {
            compile_node(
                definition,
                document,
                &format!("{}/$defs/{}", path, escape(name)),
                limits,
                count,
                work,
                deadline,
            )?;
        }
    }
    let object_keys: HashSet<&str> = [
        "properties",
        "required",
        "additionalProperties",
        "minProperties",
        "maxProperties",
    ]
    .into_iter()
    .collect();
    let array_keys: HashSet<&str> = ["items", "minItems", "maxItems", "uniqueItems"]
        .into_iter()
        .collect();
    let string_keys: HashSet<&str> = ["minLength", "maxLength"].into_iter().collect();
    let number_keys: HashSet<&str> = ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"]
        .into_iter()
        .collect();
    for key in obj.keys() {
        if ["enum", "const"].contains(&key.as_str()) {
            continue;
        }
        let valid = match ty {
            SchemaType::Object => object_keys.contains(key.as_str()),
            SchemaType::Array => array_keys.contains(key.as_str()),
            SchemaType::String => string_keys.contains(key.as_str()),
            SchemaType::Integer | SchemaType::Number => number_keys.contains(key.as_str()),
            _ => false,
        };
        if !valid
            && [
                "properties",
                "required",
                "additionalProperties",
                "minProperties",
                "maxProperties",
                "items",
                "minItems",
                "maxItems",
                "uniqueItems",
                "minLength",
                "maxLength",
                "minimum",
                "maximum",
                "exclusiveMinimum",
                "exclusiveMaximum",
            ]
            .contains(&key.as_str())
        {
            return Err(error(
                ErrorClass::InvalidSchema,
                "keyword_wrong_type",
                format!("{}/{}", path, key),
            ));
        }
    }
    if let Some(values) = obj.get("enum") {
        if values.as_array().is_none_or(Vec::is_empty) {
            return Err(error(
                ErrorClass::InvalidSchema,
                "enum_not_nonempty_array",
                path,
            ));
        }
    }
    let mut c = Constraints {
        enum_values: obj
            .get("enum")
            .map(|v| {
                v.as_array()
                    .cloned()
                    .ok_or_else(|| error(ErrorClass::InvalidSchema, "enum_not_array", path))
            })
            .transpose()?,
        const_value: obj.get("const").cloned(),
        ..Constraints::default()
    };
    if let Some(p) = obj.get("properties") {
        let p = p
            .as_object()
            .ok_or_else(|| error(ErrorClass::InvalidSchema, "properties_not_object", path))?;
        for (name, child) in p {
            charge(work, name.len() as u64)?;
            c.properties.insert(
                name.clone(),
                compile_node(
                    child,
                    document,
                    &format!("{}/properties/{}", path, escape(name)),
                    limits,
                    count,
                    work,
                    deadline,
                )?,
            );
        }
    }
    if let Some(r) = obj.get("required") {
        let a = r
            .as_array()
            .ok_or_else(|| error(ErrorClass::InvalidSchema, "required_not_array", path))?;
        for n in a {
            let s = n
                .as_str()
                .ok_or_else(|| error(ErrorClass::InvalidSchema, "required_not_string", path))?;
            charge(work, s.len() as u64)?;
            if !c.properties.contains_key(s) {
                return Err(error(
                    ErrorClass::InvalidSchema,
                    "required_not_property",
                    path,
                ));
            }
            if !c.required.insert(s.to_owned()) {
                return Err(error(
                    ErrorClass::InvalidSchema,
                    "required_duplicate",
                    format!("{}/required", path),
                ));
            }
        }
    }
    if let Some(a) = obj.get("additionalProperties") {
        c.additional = if a == &Value::Bool(true) {
            Additional::Allow
        } else if a == &Value::Bool(false) {
            Additional::Deny
        } else {
            Additional::Schema(Box::new(compile_node(
                a,
                document,
                &format!("{}/additionalProperties", path),
                limits,
                count,
                work,
                deadline,
            )?))
        };
    }
    if matches!(ty, SchemaType::Object) && matches!(c.additional, Additional::Missing) {
        return Err(error(
            ErrorClass::InvalidSchema,
            "additional_properties_required",
            path,
        ));
    }
    if let Some(i) = obj.get("items") {
        c.items = Some(Box::new(compile_node(
            i,
            document,
            &format!("{}/items", path),
            limits,
            count,
            work,
            deadline,
        )?));
    }
    if matches!(ty, SchemaType::Array) && c.items.is_none() {
        return Err(error(ErrorClass::InvalidSchema, "items_required", path));
    }
    let (min_key, max_key) = match ty {
        SchemaType::Object => ("minProperties", "maxProperties"),
        SchemaType::Array => ("minItems", "maxItems"),
        SchemaType::String => ("minLength", "maxLength"),
        _ => ("", ""),
    };
    c.min = if min_key.is_empty() {
        None
    } else {
        read_bound(obj, &[min_key], path)?
    };
    c.max = if max_key.is_empty() {
        None
    } else {
        read_bound(obj, &[max_key], path)?
    };
    if c.min.zip(c.max).is_some_and(|(a, b)| a > b) {
        return Err(error(
            ErrorClass::InvalidSchema,
            "inconsistent_bounds",
            path,
        ));
    }
    if let Some(u) = obj.get("uniqueItems") {
        c.unique = u
            .as_bool()
            .ok_or_else(|| error(ErrorClass::InvalidSchema, "unique_items_not_boolean", path))?;
    }
    for name in ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"] {
        if let Some(n) = obj.get(name) {
            if !n.is_number() {
                return Err(error(
                    ErrorClass::InvalidSchema,
                    "numeric_bound_not_number",
                    path,
                ));
            }
            charge(work, name.len() as u64)?;
            c.numeric
                .push((name.to_owned(), n.as_number().unwrap().clone()));
        }
    }
    if let (Some(lower), Some(upper)) = (
        obj.get("minimum").and_then(Value::as_number),
        obj.get("maximum").and_then(Value::as_number),
    ) {
        if binary64_value(lower) > binary64_value(upper) {
            return Err(error(
                ErrorClass::InvalidSchema,
                "inconsistent_numeric_bounds",
                path,
            ));
        }
    }
    if let (Some(lower), Some(upper)) = (
        obj.get("exclusiveMinimum").and_then(Value::as_number),
        obj.get("exclusiveMaximum").and_then(Value::as_number),
    ) {
        if binary64_value(lower) >= binary64_value(upper) {
            return Err(error(
                ErrorClass::InvalidSchema,
                "inconsistent_numeric_bounds",
                path,
            ));
        }
    }
    if let (Some(lower), Some(upper)) = (
        obj.get("minimum").and_then(Value::as_number),
        obj.get("exclusiveMaximum").and_then(Value::as_number),
    ) {
        if binary64_value(lower) >= binary64_value(upper) {
            return Err(error(
                ErrorClass::InvalidSchema,
                "inconsistent_numeric_bounds",
                path,
            ));
        }
    }
    if let (Some(lower), Some(upper)) = (
        obj.get("exclusiveMinimum").and_then(Value::as_number),
        obj.get("maximum").and_then(Value::as_number),
    ) {
        if binary64_value(lower) >= binary64_value(upper) {
            return Err(error(
                ErrorClass::InvalidSchema,
                "inconsistent_numeric_bounds",
                path,
            ));
        }
    }
    Ok(Node::Typed(ty, c))
}
fn read_bound(
    obj: &serde_json::Map<String, Value>,
    keys: &[&str],
    path: &str,
) -> Result<Option<u64>, ValidationError> {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            let bound = v
                .as_number()
                .map(binary64_value)
                .filter(|number| {
                    number.is_finite()
                        && *number >= 0.0
                        && number.fract() == 0.0
                        && *number <= 9_007_199_254_740_991.0
                })
                .map(|number| number as u64);
            return bound.map(Some).ok_or_else(|| {
                error(
                    ErrorClass::InvalidSchema,
                    "bound_not_nonnegative_integer",
                    format!("{}/{}", path, k),
                )
            });
        }
    }
    Ok(None)
}
fn escape(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}
fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn resolve_pointer<'a>(doc: &'a Value, r: &str) -> Option<&'a Value> {
    if r == "#" {
        return Some(doc);
    }
    let fragment = r.strip_prefix('#')?;
    let mut decoded_fragment = Vec::with_capacity(fragment.len());
    let bytes = fragment.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex_value(*bytes.get(index + 1)?)?;
            let low = hex_value(*bytes.get(index + 2)?)?;
            decoded_fragment.push((high << 4) | low);
            index += 3;
        } else {
            decoded_fragment.push(bytes[index]);
            index += 1;
        }
    }
    let decoded_fragment = std::str::from_utf8(&decoded_fragment).ok()?;
    let p = decoded_fragment.strip_prefix('/')?;
    let mut cur = doc;
    for token in p.split('/') {
        let mut decoded = String::new();
        let mut chars = token.chars();
        while let Some(ch) = chars.next() {
            if ch == '~' {
                match chars.next()? {
                    '0' => decoded.push('~'),
                    '1' => decoded.push('/'),
                    _ => return None,
                }
            } else {
                decoded.push(ch);
            }
        }
        cur = cur.get(decoded)?;
    }
    Some(cur)
}
fn detect_cycles(doc: &Value, work: &mut u64, deadline: Instant) -> Result<(), ValidationError> {
    fn walk_schema(
        schema: &Value,
        doc: &Value,
        path: &str,
        graph: &mut (HashSet<String>, HashSet<String>),
        work: &mut u64,
        deadline: Instant,
    ) -> Result<(), ValidationError> {
        charge_with_deadline(work, 1, deadline)?;
        let Some(object) = schema.as_object() else {
            return Ok(());
        };
        for name in object.keys() {
            charge_with_deadline(work, name.len() as u64, deadline)?;
        }
        if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
            charge_with_deadline(work, reference.len() as u64, deadline)?;
            let target = resolve_pointer(doc, reference)
                .ok_or_else(|| error(ErrorClass::InvalidSchema, "unresolved_ref", path))?;
            if graph.0.contains(reference) {
                return Err(error(ErrorClass::InvalidSchema, "reference_cycle", path));
            }
            if !graph.1.contains(reference) {
                graph.0.insert(reference.to_owned());
                let result = walk_schema(target, doc, reference, graph, work, deadline);
                graph.0.remove(reference);
                result?;
                graph.1.insert(reference.to_owned());
            }
            return Ok(());
        }
        if let Some(definitions) = object.get("$defs").and_then(Value::as_object) {
            for (name, definition) in definitions {
                walk_schema(
                    definition,
                    doc,
                    &format!("{}/$defs/{}", path, escape(name)),
                    graph,
                    work,
                    deadline,
                )?;
            }
        }
        if let Some(properties) = object.get("properties").and_then(Value::as_object) {
            for (name, property) in properties {
                walk_schema(
                    property,
                    doc,
                    &format!("{}/properties/{}", path, escape(name)),
                    graph,
                    work,
                    deadline,
                )?;
            }
        }
        for keyword in ["items", "additionalProperties"] {
            if let Some(child) = object.get(keyword).filter(|child| child.is_object()) {
                walk_schema(
                    child,
                    doc,
                    &format!("{}/{}", path, keyword),
                    graph,
                    work,
                    deadline,
                )?;
            }
        }
        Ok(())
    }
    let mut graph = (HashSet::new(), HashSet::new());
    walk_schema(doc, doc, "", &mut graph, work, deadline)
}

fn validate_node(
    node: &Node,
    references: &BTreeMap<String, Node>,
    value: &Value,
    path: &str,
    work: &mut u64,
    deadline: Option<Instant>,
) -> Result<(), ValidationError> {
    if let Some(deadline) = deadline {
        check_deadline(deadline, path)?;
    }
    if *work == 0 {
        return Err(error(
            ErrorClass::ResourceExhausted,
            "validation_work_limit",
            path,
        ));
    }
    *work -= 1;
    match node {
        Node::Ref(r) => {
            let n = references
                .get(r)
                .ok_or_else(|| error(ErrorClass::InvalidSchema, "unresolved_ref", path))?;
            validate_node(n, references, value, path, work, deadline)
        }
        Node::Typed(t, c) => {
            let matches = match t {
                SchemaType::Object => value.is_object(),
                SchemaType::Array => value.is_array(),
                SchemaType::String => value.is_string(),
                SchemaType::Integer => is_integer(value),
                SchemaType::Number => value.is_number(),
                SchemaType::Boolean => value.is_boolean(),
                SchemaType::Null => value.is_null(),
            };
            if !matches {
                return Err(error(ErrorClass::InvalidPayload, "type_mismatch", path));
            }
            if let Some(expected) = &c.const_value {
                if !json_equal_budgeted(expected, value, work, deadline)? {
                    return Err(error(
                        ErrorClass::InvalidPayload,
                        "enum_const_mismatch",
                        path,
                    ));
                }
            }
            if let Some(allowed) = &c.enum_values {
                let mut found = false;
                for candidate in allowed {
                    if json_equal_budgeted(candidate, value, work, deadline)? {
                        found = true;
                        break;
                    }
                }
                if !found {
                    return Err(error(
                        ErrorClass::InvalidPayload,
                        "enum_const_mismatch",
                        path,
                    ));
                }
            }
            match (t, value) {
                (SchemaType::Object, Value::Object(o)) => {
                    charge(work, o.len() as u64)?;
                    if c.min.is_some_and(|n| o.len() < n as usize)
                        || c.max.is_some_and(|n| o.len() > n as usize)
                    {
                        return Err(error(ErrorClass::InvalidPayload, "object_size", path));
                    }
                    for n in &c.required {
                        if !o.contains_key(n) {
                            return Err(error(
                                ErrorClass::InvalidPayload,
                                "required_missing",
                                format!("{}/{}", path, escape(n)),
                            ));
                        }
                    }
                    for (k, v) in o {
                        if let Some(s) = c.properties.get(k) {
                            validate_node(
                                s,
                                references,
                                v,
                                &format!("{}/{}", path, escape(k)),
                                work,
                                deadline,
                            )?
                        } else {
                            match &c.additional {
                                Additional::Allow => {}
                                Additional::Deny => {
                                    return Err(error(
                                        ErrorClass::InvalidPayload,
                                        "additional_property",
                                        format!("{}/{}", path, escape(k)),
                                    ))
                                }
                                Additional::Schema(s) => validate_node(
                                    s,
                                    references,
                                    v,
                                    &format!("{}/{}", path, escape(k)),
                                    work,
                                    deadline,
                                )?,
                                Additional::Missing => {
                                    return Err(error(
                                        ErrorClass::InvalidSchema,
                                        "additional_properties_required",
                                        path,
                                    ))
                                }
                            }
                        }
                    }
                }
                (SchemaType::Array, Value::Array(a)) => {
                    charge(work, a.len() as u64)?;
                    if c.min.is_some_and(|n| a.len() < n as usize)
                        || c.max.is_some_and(|n| a.len() > n as usize)
                    {
                        return Err(error(ErrorClass::InvalidPayload, "array_size", path));
                    }
                    if c.unique {
                        for index in 0..a.len() {
                            for previous in &a[..index] {
                                if !json_equal_budgeted(previous, &a[index], work, deadline)? {
                                    continue;
                                }
                                return Err(error(
                                    ErrorClass::InvalidPayload,
                                    "items_not_unique",
                                    path,
                                ));
                            }
                        }
                    }
                    if let Some(s) = &c.items {
                        for (i, v) in a.iter().enumerate() {
                            validate_node(
                                s,
                                references,
                                v,
                                &format!("{}/{}", path, i),
                                work,
                                deadline,
                            )?
                        }
                    }
                }
                (SchemaType::String, Value::String(s)) => {
                    let n = s.chars().count() as u64;
                    if c.min.is_some_and(|m| n < m) || c.max.is_some_and(|m| n > m) {
                        return Err(error(ErrorClass::InvalidPayload, "string_length", path));
                    }
                }
                (SchemaType::Integer | SchemaType::Number, _) => {
                    for (name, bound) in &c.numeric {
                        let number = binary64_value(value.as_number().unwrap());
                        let bound = binary64_value(bound);
                        let fail = match name.as_str() {
                            "minimum" => number < bound,
                            "maximum" => number > bound,
                            "exclusiveMinimum" => number <= bound,
                            "exclusiveMaximum" => number >= bound,
                            _ => false,
                        };
                        if fail {
                            return Err(error(ErrorClass::InvalidPayload, "numeric_bound", path));
                        }
                    }
                }
                _ => {}
            }
            Ok(())
        }
    }
}
fn json_equal_budgeted(
    left: &Value,
    right: &Value,
    work: &mut u64,
    deadline: Option<Instant>,
) -> Result<bool, ValidationError> {
    fn compare(
        left: &Value,
        right: &Value,
        work: &mut u64,
        deadline: Option<Instant>,
    ) -> Result<bool, ValidationError> {
        if let Some(deadline) = deadline {
            check_deadline(deadline, "")?;
        }
        charge(work, 1)?;
        match (left, right) {
            (Value::Number(a), Value::Number(b)) => {
                let left_value = binary64_value(a);
                let right_value = binary64_value(b);
                charge(
                    work,
                    a.to_string().len() as u64 + b.to_string().len() as u64,
                )?;
                Ok(left_value == right_value)
            }
            (Value::String(a), Value::String(b)) => {
                charge(work, a.len().max(b.len()) as u64)?;
                Ok(a == b)
            }
            (Value::Array(a), Value::Array(b)) => {
                if a.len() != b.len() {
                    charge(work, a.len().min(b.len()) as u64)?;
                    return Ok(false);
                }
                charge(work, a.len() as u64)?;
                for (left, right) in a.iter().zip(b) {
                    if !compare(left, right, work, deadline)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (Value::Object(a), Value::Object(b)) => {
                if a.len() != b.len() {
                    charge(work, a.len().min(b.len()) as u64)?;
                    return Ok(false);
                }
                charge(work, a.len() as u64)?;
                for (key, left) in a {
                    charge(work, key.len() as u64)?;
                    let Some(right) = b.get(key) else {
                        return Ok(false);
                    };
                    if !compare(left, right, work, deadline)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (Value::Null, Value::Null) => Ok(true),
            (Value::Bool(a), Value::Bool(b)) => Ok(a == b),
            _ => Ok(false),
        }
    }
    compare(left, right, work, deadline)
}

fn binary64_value(number: &Number) -> f64 {
    number
        .to_string()
        .parse()
        .expect("JSON numbers were validated as binary64 during parsing")
}

fn is_integer(value: &Value) -> bool {
    value
        .as_number()
        .is_some_and(|number| binary64_value(number).fract() == 0.0)
}
