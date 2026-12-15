# Next RouterLink contract

This document records the original RouterLink Next design. For the candidate's implemented wire contract and limits, use the [wire reference](routerlink-next-reference.md) and [IDL](router_link_next.proto); for integration examples, use the [canonical module guide](../../MODULE-GUIDE.md). The [v0.1.1 module guide](https://github.com/user7851/yami-router/blob/8704879dee05ae6dc4df9a470da8c3212d228cb2/MODULE-GUIDE.md) remains the reference for released v1 clients.

## Shared state

- State is one in-memory JSON tree per router instance. It survives module disconnects and is lost on router restart. The router uses no database or state file and does not impose a separate state memory quota. Modules own persistence and restoration.
- All connected modules can read and change application state. `router.subscriptions` is a read-only mirror maintained by the router. Client edits cannot alter it directly, through an ancestor, or through a wildcard.
- Reads are explicit and may select the root, an individual value, or multiple branches. Connecting does not transfer the tree. There are no state subscriptions, named outputs, or state change events.
- The router understands JSON keys, arrays, addresses, modules, and operations. Application IDs are ordinary JSON data or keys. The router does not index them as IDs or infer application ordering.

## Nested JSON addresses

Addresses are written as nested JSON. In the examples, `true` marks the end of an address for illustration; the precise command encoding is still open.

```json
{"tool":{"*":{"OS":true}}}
```

`*` matches every key at **one level**. Given the state below, a read returns both `tool.call.OS` and `tool.result.OS` with their original nesting. It does not include `tool.call.details.OS`, which is one level deeper, or unrelated siblings. A delete using the same address removes both matched `OS` branches and leaves their siblings intact.

```json
{"tool":{"call":{"OS":{"status":"ready"},"details":{"OS":{}}},"result":{"OS":{"status":"done"}}}}
```

```json
{"tool":{"call":{"OS":{"status":"ready"}},"result":{"OS":{"status":"done"}}}}
```

Wildcards are allowed for reads, deletes, and publication subscriptions. Write addresses must be exact. Arrays may be read by index; edits to arrays operate on the whole array.

## Writes and consistency

- A write adds missing branches. When an incoming object meets an existing object, merge their keys recursively. Otherwise replace the value at that address, including when either side is an array, a scalar, or `null`. Unrelated branches are preserved.
- A batch may contain several edits of the same kind. Evaluate edits in request order and report each result. Failed edits do not undo valid ones; successful edits become visible together.
- All parts of one read reflect one consistent version. A concurrent write does not switch an in-flight read to new data midway through the response.
- A value uploaded in multiple parts becomes visible only after all parts arrive and the JSON is validated. State edits do not generate publications.

## Publications and subscriptions

- Publications carry nested JSON. Modules subscribe by branch address and may use `*`. There is no separate application event type, trigger list, or selection rule.
- A module can add, remove, and replace its own subscriptions while connected. The explicit JSON value identifies the subscription; there is no subscription ID. Replacement names the old and new values. The router updates `router.subscriptions` to reflect active subscriptions.
- The delivery payload remains open. Delivering the original publication in full is a proposal, not an agreed requirement.

## Transport

- Use one RouterLink protocol for publications and state operations. The frame ceiling is **8 MiB**, including protocol fields. Frames are variable-length. The limit does not cap the size of the tree or an individual state value.
- A large result can span multiple frames for one request. Frames are correlated with that request and the last part is marked; clients do not issue a new request for each part. A single oversized JSON value supports multipart reads and writes.
- Large state transfers must not hold up small publications for the entire operation. Measure publication latency under load before selecting a default part size. `alarm` priority is deferred.
- The replacement does not support RouterLink v1 clients.

## Open wire details

- Root and leaf address encoding, literal `*` keys, array index syntax, whether `*` walks array elements, and how partial array reads retain indices.
- Missing paths, zero matches, overlapping edits, and the result of a wildcard delete that matches both application state and protected data.
- JSON equality for subscription operations, duplicate adds, missing subscriptions, queued deliveries during replacement, disconnect behavior, mirror shape, and delivered publication content.
- Frame and part envelopes, unfinished or cancelled reads and writes, and transport implementation details. Define launcher changes separately from the new protocol.
