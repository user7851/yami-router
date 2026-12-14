# Yami Router Python client

Install this repository with `python -m pip install .` on Python 3.11 or newer. The `yami` package supplies the CLI and `yami.client.Peer`; obtain the Linux or Windows executable separately using the [installation instructions](../README.md#install-and-run).

- [Module integration guide](../MODULE-GUIDE.md) — example module and application launcher, permissions, and message semantics.
- [RouterLink v1](../development/protocol/router_link.proto) — the wire contract used by `yami.client`.

Regenerate the Python messages after changing `router_link.proto`. From the repository root in a development environment:

```sh
python -m pip install grpcio-tools==1.81.1
python -m grpc_tools.protoc -I development/protocol --python_out=python/yami development/protocol/router_link.proto
```
