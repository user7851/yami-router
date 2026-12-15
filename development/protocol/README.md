# Yami Router wire protocol

[Next RouterLink contract](routerlink-next.md) and [implementation plan](../IMPLEMENTATION-ROUTERLINK-NEXT.md) define the replacement. New client bindings and the module guide will follow the new wire contract.

[`router_link.proto`](router_link.proto) defines the released v1 `RouterLink.Connect` service for Linux and Windows. See the [v1 module guide](../../MODULE-GUIDE.md) for client behavior and the [platform specification](../router-platform-specification.md) for the launcher contract. Update the [generated Python messages](../../python/README.md) and relevant documentation when changing the IDL.

[`router_module.proto`](router_module.proto) and [`conformance/`](conformance/) belong to the historical embedded `router_native` profile. They are not compatible with RouterLink.
