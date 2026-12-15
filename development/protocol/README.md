# Yami Router wire protocol

The standalone Linux/Windows candidate serves **RouterLink Next (v2)** on its production listener. Start with the [canonical module guide](../../MODULE-GUIDE.md) and [platform specification](../router-platform-specification.md). Generate clients from [`router_link_next.proto`](router_link_next.proto) and use the [wire reference](routerlink-next-reference.md) for framing, state, lifecycle and calls. Update the [generated Python messages](../../python/README.md#regenerate-bindings) when changing the IDL.

[`routerlink-next.md`](routerlink-next.md) records the original design; the [cutover plan](../IMPLEMENTATION-NEXT-CUTOVER.md) tracks integration and verification. For released v1 clients, see the [v0.1.1 module guide](https://github.com/user7851/yami-router/blob/8704879dee05ae6dc4df9a470da8c3212d228cb2/MODULE-GUIDE.md) and [v1 IDL](router_link.proto).

[`router_module.proto`](router_module.proto) and [`conformance/`](conformance/) belong to the historical embedded `router_native` profile. They are not compatible with RouterLink.
