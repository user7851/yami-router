use std::sync::Arc;

use serde_json::{Map, Value, json};

const SUBSCRIPTIONS: &[&str] = &["router", "subscriptions"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Segment<'a> {
    Key(&'a str),
    AnyKey,
    Index(usize),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum EditError {
    Protected,
    IndexInDelete,
    NotAnObject,
}

#[derive(Clone)]
pub(super) struct SharedState {
    root: Arc<Value>,
}

impl Default for SharedState {
    fn default() -> Self {
        Self {
            root: Arc::new(json!({"router": {"subscriptions": {}}})),
        }
    }
}

impl SharedState {
    pub(super) fn set_subscriptions(&mut self, subscriptions: Value) {
        if self.root["router"]["subscriptions"] != subscriptions {
            Arc::make_mut(&mut self.root)["router"]["subscriptions"] = subscriptions;
        }
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        Snapshot(Arc::clone(&self.root))
    }

    pub(super) fn write_batch<'a>(
        &mut self,
        edits: impl IntoIterator<Item = (&'a [&'a str], Value)>,
    ) -> Vec<Result<(), EditError>> {
        let mut edits = edits.into_iter().peekable();
        let Some((path, value)) = edits.next() else {
            return Vec::new();
        };
        // A single replacement has no later edit that can observe the old
        // branch. Copy the rest of the snapshot without cloning that branch.
        if !value.is_object()
            && edits.peek().is_none()
            && !touches_subscriptions(path.iter().copied())
            && path
                .iter()
                .try_fold(self.root.as_ref(), |node, key| node.get(*key))
                .is_some()
        {
            self.root = Arc::new(clone_with_replacement(&self.root, path, value));
            return vec![Ok(())];
        }
        let edits = std::iter::once((path, value)).chain(edits);
        self.apply_batch(edits, |root, (path, value)| {
            if touches_subscriptions(path.iter().copied()) {
                return Err(EditError::Protected);
            }
            write_at(root, path, value)
        })
    }

    pub(super) fn delete_batch<'a>(
        &mut self,
        edits: impl IntoIterator<Item = &'a [Segment<'a>]>,
    ) -> Vec<Result<usize, EditError>> {
        self.apply_batch(edits, delete_at)
    }

    fn apply_batch<T, R>(
        &mut self,
        edits: impl IntoIterator<Item = T>,
        mut apply: impl FnMut(&mut Value, T) -> Result<R, EditError>,
    ) -> Vec<Result<R, EditError>> {
        let mut next = Arc::clone(&self.root);
        let results: Vec<_> = edits
            .into_iter()
            .map(|edit| apply(Arc::make_mut(&mut next), edit))
            .collect();
        if results.iter().any(Result::is_ok) {
            self.root = next;
        }
        results
    }
}

fn clone_with_replacement(node: &Value, path: &[&str], value: Value) -> Value {
    let Some((key, tail)) = path.split_first() else {
        return value;
    };
    let mut replacement = Some(value);
    Value::Object(
        node.as_object()
            .expect("replacement path was found")
            .iter()
            .map(|(name, child)| {
                let child = if name == key {
                    clone_with_replacement(child, tail, replacement.take().expect("unique key"))
                } else {
                    child.clone()
                };
                (name.clone(), child)
            })
            .collect(),
    )
}

pub(super) struct Snapshot(Arc<Value>);

type Branch<'a> = (Vec<Segment<'a>>, &'a Value);

impl Snapshot {
    pub(super) fn root(&self) -> &Value {
        &self.0
    }

    /// Returns whole matched branches at concrete paths, without choosing a
    /// response envelope or a representation for partial arrays.
    pub(super) fn read<'a>(&'a self, path: &[Segment<'a>]) -> Vec<Branch<'a>> {
        read_branches(&self.0, path)
    }
}

fn read_branches<'a>(root: &'a Value, path: &[Segment<'a>]) -> Vec<Branch<'a>> {
    let mut branches = Vec::new();
    collect_branches(root, path, &mut Vec::new(), &mut branches);
    branches
}

fn collect_branches<'a>(
    value: &'a Value,
    path: &[Segment<'a>],
    concrete: &mut Vec<Segment<'a>>,
    branches: &mut Vec<Branch<'a>>,
) {
    let Some((segment, tail)) = path.split_first() else {
        branches.push((concrete.clone(), value));
        return;
    };
    match *segment {
        Segment::Key(key) => {
            if let Some(child) = value.get(key) {
                concrete.push(*segment);
                collect_branches(child, tail, concrete, branches);
                concrete.pop();
            }
        }
        Segment::AnyKey => {
            if let Some(object) = value.as_object() {
                for (key, child) in object {
                    concrete.push(Segment::Key(key));
                    collect_branches(child, tail, concrete, branches);
                    concrete.pop();
                }
            }
        }
        Segment::Index(index) => {
            if let Some(child) = value.get(index) {
                concrete.push(*segment);
                collect_branches(child, tail, concrete, branches);
                concrete.pop();
            }
        }
    }
}

fn touches_subscriptions<'a>(keys: impl Iterator<Item = &'a str>) -> bool {
    // An ancestor, the reserved branch itself, and all its descendants overlap.
    keys.zip(SUBSCRIPTIONS.iter().copied())
        .all(|(actual, reserved)| actual == reserved)
}

fn write_at(node: &mut Value, path: &[&str], value: Value) -> Result<(), EditError> {
    let Some((key, tail)) = path.split_first() else {
        merge(node, value);
        return Ok(());
    };
    let object = node.as_object_mut().ok_or(EditError::NotAnObject)?;
    let child = object
        .entry(*key)
        .or_insert_with(|| Value::Object(Map::new()));
    write_at(child, tail, value)
}

fn merge(node: &mut Value, value: Value) {
    match (node, value) {
        (Value::Object(existing), Value::Object(incoming)) => {
            for (key, value) in incoming {
                match existing.entry(key) {
                    serde_json::map::Entry::Occupied(mut entry) => merge(entry.get_mut(), value),
                    serde_json::map::Entry::Vacant(entry) => {
                        entry.insert(value);
                    }
                }
            }
        }
        (node, value) => *node = value,
    }
}

fn delete_at(root: &mut Value, path: &[Segment<'_>]) -> Result<usize, EditError> {
    if path.iter().any(|step| matches!(step, Segment::Index(_))) {
        return Err(EditError::IndexInDelete);
    }
    let wildcard = path.contains(&Segment::AnyKey);
    if !wildcard && touches_subscriptions(path.iter().map(key)) {
        return Err(EditError::Protected);
    }

    let mut targets = Vec::new();
    for (concrete, _) in read_branches(root, path) {
        let keys = concrete.iter().map(key);
        // Check all concrete matches before deleting any of them.
        if wildcard && touches_subscriptions(keys.clone()) {
            return Err(EditError::Protected);
        }
        targets.push(keys.map(str::to_owned).collect::<Vec<_>>());
    }
    for target in &targets {
        let (leaf, parents) = target.split_last().expect("root deletion was rejected");
        let mut node = &mut *root;
        for parent in parents {
            node = node.get_mut(parent).expect("matched parent exists");
        }
        // Matches are distinct and have equal depth, so earlier removals did
        // not remove any remaining target or parent.
        node.as_object_mut()
            .expect("matched parent is an object")
            .remove(leaf);
    }
    Ok(targets.len())
}

fn key<'a>(segment: &Segment<'a>) -> &'a str {
    let Segment::Key(key) = *segment else {
        unreachable!("deletion targets are concrete object keys");
    };
    key
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{EditError, Segment::*, SharedState};

    #[test]
    fn single_replacement_preserves_snapshot_and_siblings() {
        let mut state = SharedState::default();
        let path = ["app"];
        state.write_batch([(
            path.as_slice(),
            json!({"target": [1, 2], "sibling": {"keep": true}}),
        )]);
        let before = state.snapshot();
        assert_eq!(
            state.write_batch([(["app", "target"].as_slice(), json!([3]))]),
            [Ok(())],
        );
        assert_eq!(
            before.root()["app"],
            json!({"target": [1, 2], "sibling": {"keep": true}})
        );
        assert_eq!(
            state.snapshot().root()["app"],
            json!({"target": [3], "sibling": {"keep": true}})
        );
        assert_eq!(before.root()["router"], state.snapshot().root()["router"]);
    }

    #[test]
    fn writes_merge_objects_and_replace_other_values_whole() {
        let mut state = SharedState::default();
        assert_eq!(
            state.write_batch([
                (
                    ["app", "tool"].as_slice(),
                    json!({"config": {"keep": 1, "update": 2}, "list": [1, 2], "value": null}),
                ),
                (["app", "peer"].as_slice(), json!(true)),
                (
                    ["app", "tool"].as_slice(),
                    json!({"config": {"update": 3}, "list": [4], "value": {"key": 5}}),
                ),
                (["app", "tool", "value"].as_slice(), json!(false)),
            ]),
            [Ok(()), Ok(()), Ok(()), Ok(())]
        );
        assert_eq!(
            state.snapshot().read(&[Key("app")]),
            [(
                vec![Key("app")],
                &json!({"tool": {"config": {"keep": 1, "update": 3}, "list": [4], "value": false}, "peer": true}),
            )]
        );
    }

    #[test]
    fn wildcard_reads_and_deletes_one_object_level() {
        let mut state = SharedState::default();
        assert_eq!(
            state.write_batch([(
                ["tool"].as_slice(),
                json!({
                    "call": {"OS": null, "details": {"OS": {}}},
                    "result": {"OS": {"status": "done"}},
                    "array": [{"OS": true}],
                    "scalar": true,
                }),
            )]),
            [Ok(())]
        );
        let snapshot = state.snapshot();
        let pattern = [Key("tool"), AnyKey, Key("OS")];
        let matches = snapshot.read(&pattern);
        assert_eq!(matches.len(), 2);
        assert!(matches.contains(&(vec![Key("tool"), Key("call"), Key("OS")], &Value::Null)));
        assert!(matches.contains(&(
            vec![Key("tool"), Key("result"), Key("OS")],
            &json!({"status": "done"}),
        )));
        let index = [Key("tool"), Key("array"), Index(0), Key("OS")];
        assert_eq!(snapshot.read(&index), [(index.to_vec(), &json!(true))]);
        assert_eq!(
            state.delete_batch([pattern.as_slice(), index.as_slice(), pattern.as_slice()]),
            [Ok(2), Err(EditError::IndexInDelete), Ok(0)]
        );
        assert_eq!(
            state.snapshot().read(&[Key("tool")]),
            [(
                vec![Key("tool")],
                &json!({"call": {"details": {"OS": {}}}, "result": {}, "array": [{"OS": true}], "scalar": true}),
            )]
        );
        assert_eq!(snapshot.read(&pattern), matches);
    }

    #[test]
    fn batches_publish_successful_edits_together_in_order() {
        let mut state = SharedState::default();
        let before = state.snapshot();
        assert_eq!(
            state.write_batch([
                (["app"].as_slice(), json!([1, 2])),
                (["app", "item"].as_slice(), json!(9)),
                (["app"].as_slice(), json!({"item": 1})),
                (["app", "other"].as_slice(), json!(2)),
            ]),
            [Ok(()), Err(EditError::NotAnObject), Ok(()), Ok(())]
        );
        let after_writes = state.snapshot();
        assert_eq!(
            state.delete_batch([
                [Key("app"), Key("item")].as_slice(),
                [Key("router")].as_slice(),
                [Key("app"), AnyKey].as_slice(),
            ]),
            [Ok(1), Err(EditError::Protected), Ok(1)]
        );
        assert_eq!(
            before.read(&[]),
            [(vec![], &json!({"router": {"subscriptions": {}}}))]
        );
        assert_eq!(
            after_writes.read(&[]),
            [(
                vec![],
                &json!({"app": {"item": 1, "other": 2}, "router": {"subscriptions": {}}})
            )]
        );
        assert_eq!(
            state.snapshot().read(&[]),
            [(vec![], &json!({"app": {}, "router": {"subscriptions": {}}}))]
        );
    }

    #[test]
    fn exact_edits_cannot_touch_mirror_or_its_ancestors() {
        let mut state = SharedState {
            root: json!({"router": {"subscriptions": {"module": ["tool"]}}, "app": 1}).into(),
        };
        assert_eq!(
            state.write_batch([
                ([].as_slice(), json!({"app": 2})),
                (["router"].as_slice(), json!({"status": true})),
                (["router", "subscriptions"].as_slice(), json!(null)),
                (
                    ["router", "subscriptions", "module"].as_slice(),
                    json!(false)
                ),
                (["router", "status"].as_slice(), json!(true)),
            ]),
            [
                Err(EditError::Protected),
                Err(EditError::Protected),
                Err(EditError::Protected),
                Err(EditError::Protected),
                Ok(()),
            ]
        );
        assert_eq!(
            state.delete_batch([
                [].as_slice(),
                [Key("router")].as_slice(),
                [Key("router"), Key("subscriptions")].as_slice(),
                [Key("router"), Key("subscriptions"), Key("module")].as_slice(),
                [Key("router"), Key("status")].as_slice(),
            ]),
            [
                Err(EditError::Protected),
                Err(EditError::Protected),
                Err(EditError::Protected),
                Err(EditError::Protected),
                Ok(1),
            ]
        );
        assert_eq!(
            state.snapshot().read(&[]),
            [(
                vec![],
                &json!({"router": {"subscriptions": {"module": ["tool"]}}, "app": 1})
            )]
        );
    }

    #[test]
    fn wildcard_delete_rejects_a_selection_overlapping_the_mirror() {
        let root = json!({"router": {"subscriptions": [], "status": true}, "app": 1});
        let mut state = SharedState {
            root: root.clone().into(),
        };
        assert_eq!(
            state.delete_batch([[AnyKey].as_slice(), [Key("router"), AnyKey].as_slice()]),
            [Err(EditError::Protected), Err(EditError::Protected)]
        );
        assert_eq!(state.snapshot().read(&[]), [(vec![], &root)]);
    }
}
