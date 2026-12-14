# Yami Router wire protocol

[`router_link.proto`](router_link.proto) defines the standalone Linux router's `RouterLink.Connect` service. See the [module guide](../../MODULE-GUIDE.md) for client behavior and the [specification](../router-platform-specification.md) for the launcher contract. Update the [generated Python messages](../../python/README.md) and relevant documentation when changing the IDL.

[`router_module.proto`](router_module.proto) and [`conformance/`](conformance/) belong to the historical embedded `router_native` profile. They are not compatible with RouterLink.
