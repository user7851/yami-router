# Yami Router Python client

Install from the checkout root with `python -m pip install .` on Python 3.11 or newer (`python -m pip install '.[tools]'` for the MCP demo). Build the [standalone executable](../README.md#build-from-source) from the same checkout.

The standalone `yami` command, `python -m yami.cli`, `yami.cli.launch` and `yami.client.Peer` use RouterLink Next. Use a router binary and Python package from the same revision. See the [Next module guide](../MODULE-GUIDE.md) for examples and lifecycle rules. The [released v1 guide](https://github.com/user7851/yami-router/blob/8704879dee05ae6dc4df9a470da8c3212d228cb2/MODULE-GUIDE.md) is for the historical standalone profile. The embedded `router_native` profile uses a [different protocol](../development/protocol/README.md).

## Test the standalone profile

Use the standalone test list in [Linux CI](../.github/workflows/linux-ci.yml) or [Windows CI](../.github/workflows/windows-ci.yml). `test_native_smoke.py`, `test_startup_config.py`, `test_diagnostics.py`, and the `examples/run_routed_smoke.py` and `examples/run_scripted_smoke.py` scripts exercise the separate `router_native` profile, which is not included in the `yami` wheel. Running all of `python/tests` against only that wheel is not a standalone test command.

Run `smoke_router_next.py`, `smoke_reconnect_next.py` and `smoke_first_turn_next.py` with the matching router executable. CI copies the smoke files and `examples/` to an isolated directory to exercise the installed wheel. The unsuffixed smoke files retain shared test helpers and historical v1 scenarios; `first-turn-minimal.json` and `first-turn-with-history.json` are v1 profiles. Use `next-minimal.json`, `next-full.json` and `next-monitor.json` with this checkout.

## Regenerate bindings

Next message bindings live in `yami.router_link_next_pb2`. After changing the [Next IDL](../development/protocol/router_link_next.proto), regenerate from the repository root in a development environment:

```sh
python -m pip install grpcio-tools==1.81.1
python -m grpc_tools.protoc -I development/protocol --python_out=python/yami development/protocol/router_link_next.proto
```
