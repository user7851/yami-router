# Yami Router Python client

Install from the checkout root with `python -m pip install .` on Python 3.11 or newer (`python -m pip install '.[tools]'` for the MCP demo). Build the [standalone executable](../README.md#build-from-source) from the same checkout.

Before the default Python API switch, use `python -m yami.cli_next`, `yami.cli_next.launch` and `yami.client_next.Peer` with the v2 candidate; `yami`, `yami.cli` and `yami.client` on this base still target v1. See the [Next module guide](../MODULE-GUIDE.md) for examples and lifecycle rules. The [released v1 guide](https://github.com/user7851/yami-router/blob/8704879dee05ae6dc4df9a470da8c3212d228cb2/MODULE-GUIDE.md) is for the historical standalone profile. The embedded `router_native` profile uses a [different protocol](../development/protocol/README.md).

## Regenerate bindings

Next message bindings live in `yami.router_link_next_pb2`. After changing the [Next IDL](../development/protocol/router_link_next.proto), regenerate from the repository root in a development environment:

```sh
python -m pip install grpcio-tools==1.81.1
python -m grpc_tools.protoc -I development/protocol --python_out=python/yami development/protocol/router_link_next.proto
```
