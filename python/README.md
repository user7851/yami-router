# Yami Router Python client

Install from the checkout root with `python -m pip install .` on Python 3.11 or newer (`python -m pip install '.[tools]'` for the MCP demo). Build the [standalone executable](../README.md#build-from-source) from the same checkout.

The standalone `yami` command, `python -m yami.cli`, `yami.cli.launch` and `yami.client.Peer` use RouterLink Next. Use a router binary and Python package from the same revision. See the [Next module guide](../MODULE-GUIDE.md) for examples and lifecycle rules.

## Test the standalone profile

Use the standalone test commands in [Linux CI](../.github/workflows/linux-ci.yml) or [Windows CI](../.github/workflows/windows-ci.yml). Older `router_native` notes (`test_native_smoke.py`, `test_startup_config.py`, `test_diagnostics.py`, and `examples/run_*_smoke.py`) describe a separate profile, not commands for this package.

Run `smoke_router_next.py`, `smoke_reconnect_next.py` and `smoke_first_turn_next.py` with the matching router executable. CI copies the smoke files and `examples/` to an isolated directory to exercise the installed wheel. Use `next-minimal.json`, `next-full.json` and `next-monitor.json` with this checkout.

## Regenerate bindings

Next message bindings live in `yami.router_link_next_pb2`. After changing the [Next IDL](../development/protocol/router_link_next.proto), regenerate from the repository root in a development environment:

```sh
python -m pip install grpcio-tools==1.81.1
python -m grpc_tools.protoc -I development/protocol --python_out=python/yami development/protocol/router_link_next.proto
```
