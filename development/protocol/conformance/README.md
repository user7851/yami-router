# gRPC loopback conformance smokes (`router_native`)

These checks cover the [embedded `ModuleLink` profile](../../router-core-specification.md). Reproduce historical wheel runs in a separate worktree at the recorded native source revision (for example, `0799007`). For active gate tracking see the [RouterLink Next migration plan](../../ROUTERLINK-NEXT-MIGRATION-PLAN.md). Standalone Yami has its own [Linux gate](../../TRANSITION-LINUX-GATE.md).

## Python/gRPC loopback

`python_loopback_module.py` serves the `Connect` RPC using Python's gRPC runtime
and bindings generated from [the ModuleLink IDL](../router_module.proto). It does
not import `router_native` or use the Rust SDK. The runner starts the module in
the same Python event loop on an ephemeral `127.0.0.1` TCP port and uses the
installed `router_native` wheel as the gRPC client.

The peer advertises protocol 1.0 and the same unary `module-a` / `lookup` / `1.0`
contract and input/output schemas as the
[Rust scripted fixture](../../../crates/router-python/examples/scripted_module.rs).
The smoke checks Ack followed by Ready, rejects `{"query":42}` at the Router
with no Invocation observed by the peer, then invokes `{"query":"hello"}` and
checks the result and invocation ID against both the call handle and the peer.
It closes the Router, waits for the peer to observe the stream ending, and
checks that exactly one Invocation arrived. The runner bounds waits and stops
its server on success or failure. See below for the optional events scenario.

### Reproduce on Windows x64

From the repository root in PowerShell, with `uv`, a real CPython 3.14 x64
installation, rustup, and the Visual Studio C++ build tools and Windows SDK
available. Use an empty scratch directory outside the worktree. The example
keeps the Cargo cache and target, wheel, generated stubs, temp files and venv
on `E:`. Run each command successfully before proceeding.

```powershell
uv python list --only-installed
# Set this to the real interpreter from that listing, not a WindowsApps alias.
$cpython = "$env:LOCALAPPDATA\Python\pythoncore-3.14-64\python.exe"
& $cpython -VV

$scratch = "E:\yami-side-work\artifacts-non-rust-conformance"
New-Item -ItemType Directory -Force "$scratch\tmp", "$scratch\stubs", "$scratch\wheels" | Out-Null
$env:TEMP = "$scratch\tmp"
$env:TMP = $env:TEMP
$env:UV_CACHE_DIR = "$scratch\uv-cache"
$env:CARGO_HOME = "$scratch\cargo-home"
$env:CARGO_TARGET_DIR = "$scratch\target"
$env:PYTHONPYCACHEPREFIX = "$scratch\pycache"

uv venv --python $cpython "$scratch\venv"
$python = "$scratch\venv\Scripts\python.exe"
uv pip install --python $python "maturin==1.13.3" "grpcio==1.81.1" "grpcio-tools==1.81.1" "protobuf==6.33.6"
& "$scratch\venv\Scripts\maturin.exe" build --release --locked --interpreter $python --out "$scratch\wheels"
$wheel = (Get-ChildItem "$scratch\wheels\router_native-*.whl").FullName
uv pip install --python $python --no-index $wheel

& $python -m grpc_tools.protoc -I development/protocol `
  "--python_out=$scratch\stubs" "--grpc_python_out=$scratch\stubs" `
  development/protocol/router_module.proto
$env:PYTHONPATH = "$scratch\stubs"
& $python development/protocol/conformance/run_python_loopback_smoke.py
```

With the same installed wheel and generated stubs, run
`& $python development/protocol/conformance/run_python_items_smoke.py` to check
the direct Python items API: negotiated JSON items followed by a terminal,
rejection before Ready without negotiation, and legacy unary/events with or
without the optional items offer.

Expected output (exit code 0):

```text
Python/gRPC loopback: Ack/Ready, schema rejection before dispatch, one correlated success, close
```

## Node.js/gRPC loopback

[`node/loopback_module.cjs`](node/loopback_module.cjs) is a separate gRPC server.
It loads the same [IDL](../router_module.proto) at startup with
`@grpc/proto-loader` and serves `ModuleLink.Connect` with `@grpc/grpc-js`.
It does not use generated stubs, the Python server, or the Rust SDK. The runner
starts it as a child process on an ephemeral `127.0.0.1` port and uses the
installed `router_native` wheel as the client.

The smoke checks the same protocol 1.0 unary lookup as the Python smoke. It
waits for Ack/Ready, checks that `{"query":42}` raises a schema error, then
checks the successful terminal and closed update for `{"query":"hello"}`.
After Router close, Node drains gRPC and reports that it saw one Connect end
and exactly one Invocation with the valid call's ID. This final count detects
even a late dispatch of the rejected payload. The runner bounds startup, RPC
and shutdown waits and kills and reaps the child if it has not exited.

This is a plaintext TCP, single-generation smoke. It does not cover TLS, UDS,
Health, Transfer, cancellation, or the router's production module launcher.

### Reproduce on Windows x64

From the repository root in PowerShell, with `node` and `npm.cmd` on `PATH`
(verified with Node.js 26.15.0 and npm 11.21.3). Use an existing venv with a
compatible installed `router-native` wheel, or install a wheel matching your
interpreter and platform. If you need to build the wheel, use the venv,
`maturin` build and wheel install steps above. For Node, skip the `grpcio`,
`grpcio-tools` and `protobuf` dependencies, stub generation and `PYTHONPATH`.

```powershell
$scratch = "E:\yami-side-work\artifacts-non-rust-conformance"
New-Item -ItemType Directory -Force "$scratch\tmp" | Out-Null
$env:TEMP = "$scratch\tmp"
$env:TMP = $env:TEMP
$env:npm_config_cache = "$scratch\npm-cache"
$python = "$scratch\venv\Scripts\python.exe"

# Optional, if the venv exists but the matching wheel is not installed:
# uv pip install --python $python --no-index "$scratch\wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl"

npm.cmd --prefix development/protocol/conformance/node ci --ignore-scripts
& $python -B development/protocol/conformance/run_node_loopback_smoke.py
```

Expected output (exit code 0):

```text
Node/gRPC loopback: Ack/Ready, schema rejection before dispatch, one correlated success, close
```

### Negotiated operation items

With the same Node dependencies and an installed wheel that supports
`EndpointConfig(enable_items=True)`, run:

```powershell
& $python -B development/protocol/conformance/run_node_items_smoke.py
```

The Node peer checks the exact optional `operation-items` 1.0 offer on the
wire. With the profile offered and selected, the client receives two JSON
items tagged with the operation's item schema, followed by a correlated success
terminal and `closed`. The other three offer/selection combinations for an
items descriptor fail before Ready with no Invocation on the wire. Unary and
events still complete with or without the unused offer, and the Router
rejects an items invocation on those operations before dispatch.

For each of gap, duplicate, and out-of-order item sequences, the peer
interleaves two calls on the same Connect. The client checks that `alpha`
receives its exact two-item prefix, then an invocation-local `protocolerror`
terminal and `closed`. The invalid item must not be delivered. `beta` receives
both of its own items, a correlated success terminal, and `closed`. The Router
stays ready, and after disconnect the runner checks the peer saw both
invocation IDs on one Connect stream.

## Two concurrent events calls (B-02 / valid sequence case of B-06)

After completing the setup above for each peer, run the same entry points with
`--events`. Use an installed wheel that supports `RouterInstance` events.

```powershell
& $python -B development/protocol/conformance/run_python_loopback_smoke.py --events
& $python -B development/protocol/conformance/run_node_loopback_smoke.py --events
```

Each peer advertises `lookup` in `events` mode with capacity for two calls on
one Connect stream. The client submits `alpha` and `beta` concurrently. The
peer waits until **both** distinct invocations arrive, then sends progress
events in wire order `alpha:7`, `beta:20`, `alpha:8`, `beta:21`, followed by
one success terminal for each call. No timing delays determine that order.

The shared client check asserts each handle receives only its own two exact
events, with invocation ID, sequence, event kind and payload, followed by its
own successful result and `closed`. The distinct sequence baselines demonstrate
per-call contiguous sequencing. After closing the Router, both runners check
the peer observed exactly the two matching IDs and one Connect stream. Exit
code 0 reports `two interleaved calls, contiguous sequences, one terminal each,
close` for each peer.

This covers the valid streaming case only. See below for sequence rejection.

### Module E verification

On Windows x64 (build 26100), CPython 3.14.7, grpcio 1.81.1, Node.js 26.15.0,
and npm 11.21.3, each unary smoke passed and each `--events` smoke passed
three consecutive runs (all exit 0). Python bindings were regenerated from
the checkout's IDL; Node loaded that IDL directly. The client used the
previously built and installed `router_native-0.1.0-cp314-cp314-win_amd64.whl`
from `0a87a8a` (SHA-256
`d2c0321fe519b52218c99f4d76c5c8f65a2a0160a2c72bb274c0f4c1c3317cc7`).
The wheel's production sources, manifests, lockfile and IDL are unchanged in
this fixture-only slice.

## Invocation-scoped event sequence rejection (B-06)

With the same setup as `--events`, run each case separately against both peers:

```powershell
foreach ($case in 'gap', 'duplicate', 'out-of-order') {
  & $python -B development/protocol/conformance/run_python_loopback_smoke.py --sequence-error $case
  & $python -B development/protocol/conformance/run_node_loopback_smoke.py --sequence-error $case
}
```

Each peer uses the same two-call barrier and sends `alpha:7`, `beta:20`,
`alpha:8`, one invalid `alpha` event, then `beta:21` and `beta`'s success
terminal. The invalid sequence is `10` (gap), `8` (duplicate of the most recent
event), or `7` (out of order, older than the most recent event); all other frame
fields are valid, including a distinct message ID. The peer sends no `alpha`
terminal.

The client checks that `alpha` receives its exact accepted prefix, then a local
`failed` terminal with cause `protocolerror` and execution `possiblystarted`
(Python API spellings), no result, and `closed`. The invalid event must not be
delivered. `beta` receives both events, its correlated success terminal, and
`closed`; the Router stays ready, and the peer observes both invocation IDs on
one Connect stream. Each case reports `accepted prefix, invocation error,
healthy neighbor, close` on exit 0. This covers invocation-scoped sequence
rejection over plaintext gRPC loopback, not the full §14 gate.

Verified on Windows x64 (build 26100), CPython 3.14.7, grpcio 1.81.1, and
Node.js 26.15.0 against the installed integrated Windows wheel from `4384b9d`.
All six rejection runs and both peers' unary and valid `--events` runs exited 0.

## Python routed root handles (partial E-01)

On Windows x64, `8e44e98` passed the scripted and routed smokes using a fresh
CPython 3.14.7 wheel and fixtures built from that revision. The routed TLS
fixture held one root active while a second delegated to another module and
returned its correlated outcome. It verified rejection by a different Router,
addressed cancellation, repeatable terminal reads, compatibility with legacy
`invoke()`, and an `unknown / transportlost / possiblystarted` outcome retained
after source disconnect without replay. This fixture does not cover Python
child handles or restart recovery.

Both independent peers passed unary, interleaved events, all three B-06 cases,
and the items smoke against that wheel. Python bindings were regenerated from
the checked-out IDL (grpcio and grpcio-tools 1.86.0); Node.js 26.15.0 loaded
the same IDL. These peers exercise `RouterInstance` regressions. The separate
Python/gRPC D-09 runner also passed negotiated cancellation and legacy success
using the same revision's `router-transport` library test binary.

## Routed cancellation (D-09)

Use the Python/gRPC setup and current generated stubs above; this smoke does
not require a wheel. The wheel's `RoutedRouter` supports routed TLS calls but
does not offer `route-cancel` 1.0. Instead, build the existing `router-transport`
library test binary and pass its executable path to the Python runner:

```powershell
cargo test --locked -p router-transport --lib --no-run
# Use the router_transport-*.exe path printed by Cargo.
& $python -B development/protocol/conformance/run_python_route_cancel_smoke.py $testBinary
```

The existing Rust fixture configures and dispatches an admitted `lookup` route
between two independent Python ModuleLink peers on ephemeral TCP loopback.
When the source selects the offer, it sends `RouteCancel` for the original
request ID only after the target receives its invocation. The target checks the
exact `Cancel.invocation_id` and withholds its terminal. The source checks the
single correlated `RouteResponse` is `UNKNOWN / CANCELLED_CAUSE /
POSSIBLY_STARTED` after grace. When the source leaves the offer unselected, it
sends no extension frame and receives the ordinary successful response.

### Linux verification

On Linux 6.18.66 x86_64, the D-09 runner passed both negotiated cancellation
and legacy success at `b02676b0b6cb1e459b44cb2764fc24666b580fd0`. It used the
`router-transport` library test binary from that revision and Python bindings
generated from its IDL (CPython 3.14.10, grpcio and grpcio-tools 1.81.1,
protobuf 6.33.6). The initial Python/gRPC setup could not load `libstdc++.so.6`;
stub generation and the peer runs succeeded with the VM's existing Nix C++
runtime on the process library path.

Both independent peers also passed unary, interleaved events, all three B-06
sequence-rejection cases, and the items smoke (including gap, duplicate and
out-of-order) against a fresh installed wheel from that revision. D-09 used
the Rust test binary rather than the wheel. See the
[handoff at `0799007`](https://github.com/user7851/yami-agent/blob/0799007/development/IMPLEMENTATION-HANDOFF.md) for the full Linux
gate and IPv6 reruns. On the VM, `/home/user/router-gate-b02676b/summary.txt`
indexes results, with the D-09 run in `logs/python-grpc-D09.log`.

## Causal work and child status (E slice)

Generate grpcio stubs from the checked-out IDL and install `cryptography` in
the fixture's Python environment. Pass the `router-transport` library test
executable printed by `cargo test --locked -p router-transport --lib --no-run`:

```powershell
& $python -B development/protocol/conformance/run_python_causal_work_smoke.py $testBinary
```

The independent peers use ephemeral localhost TLS and assert receipt of the
outbound fixture credential. The Rust host prepares a child-enabled owner,
opens each remote Connect, and separately binds Ready before attachment. The
legacy peer selects neither profile, completes a unary invocation, and is
disconnected if it sends an unselected base frame. The base-only peer runs a
correlated BranchGroup but cannot query status. The fully negotiated peer
creates two children, correlates pipelined query/cancel replies by message ID
independently of the terminal notice, and verifies that cancelling one child
leaves its parent and sibling live. The terminal snapshot remains readable
after parent settlement. A foreign Connect and a replacement reusing the
original module ID, generation and credential see `not_found` for old tasks.

Expiry-marker timing is tested separately by the Rust loopback fixture. This
runner does not exercise public Python owner opt-in, authenticated reconnect
retention, or a BranchGroup whose invocation also uses Transfer.

## Ordered source routing (F slice)

Use the Python/gRPC setup above and generate stubs from the IDL of the tested
revision. Pass the `router-transport` library test executable from that revision
(built with `cargo test --locked -p router-transport --lib --no-run`):

```powershell
& $python -B development/protocol/conformance/run_python_ordered_source_smoke.py $testBinary
```

Three independent grpcio scenarios reject a wrong Ready generation, reject
startup when the peer leaves `ordered-source/1.0` unselected, and exercise
negotiated routing. The typed Rust fixture selects one ordered and one
acceptance-order route and leaves a matching snapshot rule unselected. Python
checks the exact target invocation lists and the correlated
`volatile-accepted-1` ACKs, including ACKs for events that never dispatch. Rust
checks the separate local reports: zero establishes a baseline, a forward jump
and an absent sequence report `event_gap`, and the unrelated route continues.

To check replacement, the target holds an invocation open while the source
observes an ACK for a pending event and closes its stream. The fixture waits
for retirement before releasing the target terminal. A replacement with the
same wire generation gets a fresh registration and baseline; the existing
targets see only the expected new events. This is source-session replacement
within one Rust owner on TCP loopback, with no wheel or public Python owner. It
does not exercise a router-process restart, durable replay, or deployment
transports.

## Transfer readiness and result references (G-03–G-06 slice)

Regenerate the Python stubs from the current IDL and use the same Rust library
test binary setup as above. No wheel is required:

```powershell
& $python -B development/protocol/conformance/run_python_transfer_smoke.py $testBinary
```

The independent grpcio module selects `transfer-result/1.0` and
`transfer-grant-ready/1.0`, installs a one-shot grant, and exchanges chunked
data and a receipt. The runner covers valid reference delivery and scoped read,
non-OK trailers after Receipt, incorrect reference metadata, and a reference
sent after Receipt while OK trailers are withheld. It also checks that repeat
receive attempts do not open another RPC. The Rust tests separately exercise
wrong-Connect acknowledgments, the original deadline, cancellation, and
lease/revocation. This is loopback interoperability with a Rust Router owner;
it does not exercise the public Python owner or deployment transports.

The Windows integration handoff records the Transfer and D-09 reruns alongside
the Rust BranchGroup loopbacks. The independent peers use a fresh CPython 3.14.7
environment with grpcio/grpcio-tools 1.81.1 and protobuf 6.33.6, with bindings
generated from the unchanged IDL. These runners do not exercise Transfer receipt
handling inside a BranchGroup.

### Installed Python Transfer owner

With `grpcio`, `grpcio-tools`, and `cryptography` installed in the test
environment, use the generated Python stubs from the commands above and put a
fresh installation of the wheel on `PYTHONPATH`. Then run:

```text
python development/protocol/conformance/run_installed_transfer_smoke.py
```

This uses an independent module over localhost TLS with a generated certificate
and fixture token. It checks public reference delivery and chunked reads,
read denial before delivery and on a different handle, cancellation, expiry,
close, non-OK trailers, wrong reference metadata, and early publication.
