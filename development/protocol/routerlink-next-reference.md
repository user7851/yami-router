# RouterLink Next (v2) wire reference

The standalone candidate's production listener serves only v2, with authenticated bootstrap access, lifecycle and calls. The [IDL](router_link_next.proto) defines frame layouts and enum values; this reference describes their runtime semantics. The release workflow stages this reference, `router_link_next.proto` and `MODULE-GUIDE.md` together. See the [canonical module guide](../../MODULE-GUIDE.md) for integration examples and the [platform specification](../router-platform-specification.md#launcher-contract) for process startup. Cross-platform part-size measurements are still in progress; the 8 MiB envelope limit is independent of the default part size.

## Transport and correlation

- One bidirectional gRPC stream: `/yami.router.v2.RouterLink/Connect`, `ClientFrame` to `ServerFrame`, without compression or v1 fallback. Keep both directions open while awaiting results: client EOF ends the session.
- First client frame: `Hello(participant, token)` with `request_id=0`. On success the first reply is `Ready`, also ID zero. Authenticate against the router's credentials for that participant; a second live Connect for the same name is rejected. Send no commands before `Ready`; `Hello` carries no subscriptions or operations. `Ready` is a connection snapshot, not a state snapshot.
- Both envelopes have `uint64 request_id = 1` and a `oneof body`. New commands have positive IDs strictly increasing in initial send order, with gaps allowed. `upload_part` reuses its write ID; `Cancel` and `Complete` each take a fresh command ID. IDs are scoped to Connect and never wrap, resume, or serve as idempotency keys.
- `Ready`, `Delivery`, `PeerChanged` and `Invoke` use ID zero. Each command has one terminal on its own ID if the stream stays healthy: the normal terminal below or `RequestError`. Different IDs may complete out of order. No separate acknowledgment opens an upload or accepts a call for execution.

| Client body (envelope tag) | Input | Normal server terminal |
| --- | --- | --- |
| `hello` (2) | `participant`, `token` | `ready` (ID zero) |
| `publish` (3) | `json` | `publish_ack` |
| `subscription_change` (4) | one of `add`, `remove` (address bytes) or `replace` (`old`, `new` address bytes) | `change_ack` |
| `state_read` (5) | `json` | final `result_part` |
| `state_write` (6) | one of inline `json` or positive `upload_bytes` | final `result_part` |
| `state_delete` (7) | `json` | final `result_part` |
| `upload_part` (8) | `Chunk` for an existing `state_write` | no independent terminal |
| `cancel` (9) | `target_id` | `cancel_ack` |
| `activate` (10) | `operations` (may be empty) | `change_ack` |
| `call` (11) | `operation`, `json`, `timeout_ms`, optional `target` (`PeerRef`) | `call_result` |
| `complete` (12) | `invocation_id`, `succeeded`, `json` | `change_ack` |

Server body tags are `ready` (2), `delivery` (3), `publish_ack` (4), `result_part` (5), `change_ack` (6), `cancel_ack` (7), `request_error` (8), `peer_changed` (9), `invoke` (10), and `call_result` (11). The IDL is authoritative for nested field tags and types; the JSON here describes byte-field contents, not protobuf JSON mapping.

## JSON and addresses

Each `json` or address byte field, or assembled multipart document, is one RFC 8259 UTF-8 JSON text, without BOM or non-whitespace suffix. Reject duplicate decoded object keys, non-JSON constants and unpaired surrogates. Compare keys without Unicode normalization. State numbers retain exact value or original lexeme; do not round through `double`.

An address is `true` (stop here, or select the root) or a one-key object whose value is another address. For example, `{"rows":{"*":{"#1":true}}}` selects the second element of each array under the `rows` object. An address is not a dotted string or a multi-key projection.

| Step | Meaning |
| --- | --- |
| `"*"` | Any key at one object level, including a literal `*`; does not traverse arrays. |
| `"#0"`, `"#1"`, … | Zero-based array index; decimal, no leading zeros except `0`. An out-of-range index never matches, including one too large for a machine integer. |
| `"~*"`, `"~#0"`, `"~~meta"` | Exact keys `*`, `#0`, `~meta`. Prefix any literal key starting with `#` or `~` with `~`. Other `~` escapes are invalid. |
| Other string | Exact object key, including `"0"`, `"a.b"` or `""`. |

Type mismatches do not match. Address escaping applies only to selectors, never to data keys. Read and subscription matching allow indices; edit addresses disallow indices. Write addresses also disallow wildcards. A whole array may still be read, replaced, or deleted by its address.

## Shared state

One volatile tree per router, accessible to all connected peers. No state-change events, named outputs, automatic snapshot transfer, or router-managed persistence. Disconnect does not delete application state; restarting the router resets it.

| Command | JSON input | `{"results":[...]}` element |
| --- | --- | --- |
| Read | `{"addresses":[A,...]}` | Exact: `{"status":"ok","value":V}` or `not_found`. Wildcard: `{"status":"ok","value":P,"paths":[A,...]}` or `no_match`. Invalid selector: `invalid_address`. |
| Write | `{"edits":[{"address":A,"value":V},...]}` | `{"status":"ok"}` or `invalid_edit`, `invalid_address`, `protected_path`, `type_conflict`. |
| Delete | `{"edits":[{"address":A},...]}` | `{"status":"ok"}` or `invalid_edit`, `invalid_address`, `protected_path`, `not_found` (exact), `no_match` (wildcard). |

The lists must be nonempty. Results are ordered one per input, even for duplicates, overlaps or an entirely unsuccessful batch. Invalid outer shape, extra outer fields or missing required outer fields produce `INVALID_COMMAND`; bad JSON produces `INVALID_JSON`. A malformed edit object produces the per-edit `invalid_edit`. `null` is a value, not absence. Status-only rows omit `value` and `paths`.

- Read takes one consistent snapshot, including the subscription mirror. A wildcard result projects matched branches from the root and lists exact matched paths in traversal order (object keys in UTF-8 byte order). Projected arrays retain original length and fill unselected slots with `null`; `paths` distinguishes padding from selected `null`. Whole selected branches retain all their data. For `{"rows":{"a":[0,null,2]}}`, the wildcard selector above returns `{"status":"ok","value":{"rows":{"a":[null,null,null]}},"paths":[{"rows":{"a":{"#1":true}}}]}`.
- A write/delete batch evaluates edits in order against the current working version at commit, not a snapshot taken when upload began. Successful edits are visible together; a failed edit does not undo others. Write recursively merges object/object, otherwise replaces the value, including arrays and `null`. Missing intermediate objects are created; traversing an existing non-object gives `type_conflict`. Delete removes whole branches without pruning empty parents or shifting array elements.
- The tree starts with `{"router":{"subscriptions":{}}}`. Direct edits of the mirror, an ancestor (including the root) or a descendant fail with `protected_path`; siblings such as `router.settings` are writable. If any actual wildcard-delete match intersects the mirror, the entire edit fails before deleting anything. Other edits in its batch still run. A state edit's `RequestError` means no commit; a lost terminal after possible commit does not.

## Publications, subscriptions and access

- `Publish.json` is delivered byte-for-byte as `Delivery.json`, with authenticated `sender` and `sender_generation` from the router. Match by path presence, including `null`; `true` matches any valid document. At most one delivery per matching session, including the sender if eligible. Subscription matching does not redact fields, and there is no replay or processing acknowledgment. Check the actual encoded `Delivery` before fan-out even if no one matches. An oversized one gives `FRAME_TOO_LARGE` for the publish.
- `PublishAck(queued, skipped)` counts accepted outbound queues and eligible recipients whose enqueue failed. No eligible recipients is success `(0,0)`; policy-denied recipients are not counted. A slow recipient whose outbound is full is disconnected. Ordinary publication routing to a subscribed peer does not require `Activate`.
- Add an existing selector → `NO_CHANGE`; remove a missing selector → `NOT_FOUND`. Replace validates both selectors then checks admission of the new one: missing old → `NOT_FOUND`; equal old/new → `NO_CHANGE`; otherwise remove old and ensure one new → `OK`, even if new already exists. Equality is structural, not equality of match sets. Replace is atomic; prior queued deliveries can still arrive. A subscription belongs to its Connect, and disconnect clears it. `router.subscriptions` maps names with nonempty sets to arrays of selectors sorted by original step strings (UTF-8 bytes, shorter prefix first).
- **Cutover policy:** `modules.<id>.access` has `publish`, `subscribe` (lists of exact two-key channel addresses), `provide`, and `call` (lists of exact operation names). Each list has at most 32 input entries; omission or empty means deny in that direction. Unknown fields and invalid rules fail bootstrap. On managed publish the JSON must contain exactly one namespace key and one leaf key under it, both `[A-Za-z0-9_-]+`, with arbitrary JSON under the leaf. Managed add and replace-new require exact allowed channels; remove may act on the session's own set. Fan-out also checks the recipient's permission for the classified channel; a document that is not a single channel can only reach an unrestricted recipient. Policy is attached to the authenticated participant; the bootstrap owner is unrestricted in all four directions. `provide` is checked atomically on activation; `call` is checked before handoff. Denials return `PERMISSION_DENIED`. There is no per-role state ACL or v1 `read_variables`.

## Lifecycle and calls

`PeerRef` is `(participant, generation)`: a positive generation identifies one Connect within one router instance. A fresh Connect gets a fresh generation even with the same credentials; after router restart, equal numbers are not evidence of the same session. Participant and operation names are 1–128 ASCII bytes, dot-separated nonempty `[A-Za-z0-9_-]+` segments.

`Ready(generation, peers)` lists the new connection as `CONNECTED` and all existing peers at the admission point, ordered by participant name. There are no disconnected entries. `PeerChanged` reports `CONNECTED`, `ACTIVE` or `DISCONNECTED`; only `ACTIVE` has operation names. `DISCONNECTED(old)` precedes `CONNECTED(new)` for the same name. Admission, subscription mutation, activation, routing, handoff, completion and disconnect have an ordering at the router. Small frames preserve that order per recipient, interleaved with state parts: a delivery from an old generation can precede that generation's disconnect notification but cannot follow it. The router queues the activation ack on the activating peer before announcing it `ACTIVE` or sending it new invocations; a full small-frame queue closes the affected Connect rather than losing lifecycle messages silently.

Subscribe and await `OK`/`NO_CHANGE` before activating. `Activate` takes up to 32 distinct operation names; empty is valid. First activation gives `OK`; repeating the same set gives `NO_CHANGE`; changing the set on that Connect is `INVALID_COMMAND`. Only `ACTIVE` peers execute calls. Neither activation nor `Ready` proves application-specific readiness or state initialization.

`Call` requires one JSON document and a `timeout_ms` of 1–300000. Unpinned selection requires exactly one active provider of the operation; pinned selection matches both name and generation, with no fallback to a replacement. `Invoke(invocation_id, caller, operation, json, timeout_ms)` carries an authenticated caller reference and the original budget, not a fresh deadline. The positive invocation ID is separate from either peer's request IDs and isn't reused in the router process. Handoff and the server deadline clock start when `Invoke` enters the executor's outbound queue. The pending table (1024 per router process) can refuse a call before handoff. Queueing never proves execution.

| `CallOutcome` | `CallReason` | Handoff / result fields |
| --- | --- | --- |
| `SUCCEEDED`, `FAILED` | `NONE` | Valid `Complete` from exact executor; `executor` and one JSON document (possibly `null`). |
| `UNAVAILABLE` | `NO_EXECUTOR`, `TARGET_QUEUE_CLOSED` | No handoff; neither executor nor JSON. |
| `AMBIGUOUS` | `MULTIPLE_EXECUTORS` | No handoff; neither executor nor JSON. |
| `RESOURCE_EXHAUSTED` | `PENDING_CAPACITY` | No handoff; neither executor nor JSON. |
| `UNKNOWN` | `DEADLINE`, `TARGET_DISCONNECTED` | Handoff occurred; include `executor`, omit JSON. Side effects may already have happened. |

Only a valid `Complete` on the original executor Connect before deadline wins. The caller gets `CallResult` on its call ID; the executor gets `ChangeAck(OK)` on its completion ID. Unknown, foreign, duplicate or late invocation IDs get `NOT_FOUND` without a second caller result. Invalid or oversized commands receive `RequestError`: check the encoded `Invoke` before handoff and the encoded `CallResult` before accepting `Complete`. An oversized completion does not settle the call; a fitting completion can still arrive before deadline. Deadline wins at equality. After handoff, executor disconnect settles live callers with `UNKNOWN`; caller disconnect drops its pending result without undoing execution. No replay or rebinding occurs. `Cancel` cannot revoke a live `Call`.

## Boundaries, transfers and failures

**8 MiB = 8,388,608 bytes inclusive** applies to the complete serialized protobuf envelope in each direction, including tags, lengths, IDs, nested bodies and part metadata, excluding gRPC/HTTP2 framing. Configure send and receive limits; check actual received length and serialized outgoing size, not just JSON length. Choose each chunk payload to fit its actual ID, index, and `last` flag; there is no fixed payload ceiling derived by subtracting a constant. For example a `result_part` with ID 1, index 0 and `last=true` has 14 bytes of protobuf overhead near this limit; index 128 adds three.

The current server result-part target defaults to **64 KiB (65,536 bytes)**. A direct host can set the optional top-level bootstrap `result_part_bytes` to an integer from 1 through 8,388,608. It is a byte target; the actual part can be smaller to fit the envelope or the remaining result. The Python `Peer(part_bytes=...)` controls uploads independently, currently at 256 KiB by default. Neither value is negotiated or a receiving-side assumption. The [Linux/Windows measurement matrix](../IMPLEMENTATION-NEXT-BENCH-RESULT-PARTS.md) is still in progress; no final cutover default or latency guarantee is implied.

Only `StateWrite` can upload multipart; all state results (even small ones) are `result_part`. A `Chunk` has contiguous zero-based `index`, nonempty `data`, and `last` on the final part only. Parse after assembly: UTF-8 code points can cross part boundaries. Keep reassembly per request ID. When both classes are ready, send one transfer part then one small/control frame, cycling among ready transfer IDs; this does not preempt a gRPC write already in progress. The server has a small-frame queue of 64 and a one-frame handoff to the response stream; those are implementation bounds, not IDL constants. Do not expose partial results. A `RequestError` following preliminary parts discards them.

| Situation | Rule |
| --- | --- |
| `StateWrite.upload_bytes=N` | Zero → `INVALID_MULTIPART`. Otherwise open staging for exactly `N` bytes, without reserving that amount in advance. Before final part the total must be less than `N`; on final part it must equal `N`. Bad index, empty part or bad length/`last` → `INVALID_MULTIPART`, discard staging. Valid `last` enables parse and validation; it is not commit. |
| Unsolicited or late upload part | ID zero, above the command high-water mark, or for a live non-upload operation is fatal. Extra part after valid `last` but before commit rejects the upload. Finished, committed or skipped IDs at or below the high-water mark do not reopen uploads and get no second terminal. |
| `Cancel(target_id)` | Positive target smaller than cancel ID. When cancel wins against active read or pre-commit write, enqueue `RequestError(CANCELLED)` on target before `CancelAck(CANCELLED)` on cancel ID. Parts already released to the writer can precede this error. After commit/completion (or for an absent ID) → `NOT_ACTIVE`; live noncancellable operation → `NOT_CANCELLABLE`. |
| No transfer progress | Local idle timeout, not total duration. Valid upload parts or read parts handed to the ordered writer count as progress. Before commit/read completion, expire with `TRANSFER_TIMEOUT` or close if the terminal cannot be queued. For reads, handing off `last` wins against a later cancel; for writes, commit wins. |
| Stream loss | Discard staging, snapshots and incomplete results; committed edits survive a disconnect. If a committed result cannot be delivered, close the stream rather than substituting `RequestError`. Started mutations without a usable terminal have uncertain outcomes; never replay automatically. |

Invalid handshake, malformed or oversized inbound protobuf, missing/unknown body, or invalid command ID can end the RPC without a command terminal. After decoding, envelope violations use gRPC `INVALID_ARGUMENT`; bad credentials use `UNAUTHENTICATED`, a duplicate live name `ALREADY_EXISTS`. Invalid command data (including a missing nested `oneof`) uses correlated `RequestError`. `INVALID_ADDRESS` applies to invalid subscription selectors; malformed selectors inside valid state batches use per-entry statuses. `RESOURCE_EXHAUSTED` in `RequestError` indicates temporary resource exhaustion, not a separate per-value size cap. Zero/`UNSPECIFIED` is not a valid terminal status; `CallReason.NONE` is the valid zero reason for completed calls. `ErrorCode` has no diagnostic text field. A client seeing wrong correlation, malformed result parts or an invalid terminal must close Connect and discard incomplete results.

See the [base wire decisions](../IMPLEMENTATION-NEXT-WIRE.md), [runtime compatibility rules](../IMPLEMENTATION-NEXT-RUNTIME-COMPAT.md) and [cutover checklist](../IMPLEMENTATION-NEXT-CUTOVER.md) for rationale and remaining verification.
