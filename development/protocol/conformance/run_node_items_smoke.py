"""Exercise the installed-wheel items API against the independent Node/gRPC peer."""

import asyncio

from loopback_checks import TIMEOUT, check_completion, check_events_call, check_protocol_failure
from router_native import EndpointConfig, RouterInstance
from run_node_loopback_smoke import run_fixture


async def check_items(call, first_sequence, first_value):
    for offset in range(2):
        update = await call.next_update()
        assert update == {
            "type": "item",
            "invocation_id": call.invocation_id,
            "sequence": first_sequence + offset,
            "payload": {"value": first_value + offset},
        }, update


async def check_calls(router, mode, sequence_error):
    if mode != "items":
        try:
            await router.invoke({"query": "hello"}, output_mode="items")
        except ValueError as error:
            assert "output_mode='items'" in str(error), error
        else:
            raise AssertionError("items invocation accepted on legacy operation")

    if mode == "events" or sequence_error:
        alpha, beta = await asyncio.gather(
            router.invoke({"query": "alpha"}, output_mode=mode),
            router.invoke({"query": "beta"}, output_mode=mode),
        )
        assert alpha.invocation_id != beta.invocation_id
        if mode == "events":
            await check_events_call(alpha, "alpha", 7)
            await check_events_call(beta, "beta", 20)
        else:
            await check_items(alpha, 7, 1)
            await check_protocol_failure(alpha)
            await check_items(beta, 20, 11)
            await check_completion(beta, "beta")
            assert router.is_ready(), "item sequence rejection ended the session"
        return {"alpha": alpha.invocation_id, "beta": beta.invocation_id}

    if mode == "items":
        call = await router.invoke({"query": "hello"}, output_mode="items")
        await check_items(call, 7, 1)
    else:
        call = await router.invoke({"query": "hello"})
    await check_completion(call, "hello")
    return {"hello": call.invocation_id}


async def check_case(mode, *, offer, select=False, sequence_error=None):
    fixture_args = [mode]
    if sequence_error:
        fixture_args.append(sequence_error)
    if offer:
        fixture_args.append("--offer-items")
    if select:
        fixture_args.append("--select-items")
    expect_ready = mode != "items" or (offer and select)

    async def check_router(endpoint):
        settings = dict(
            module_id="module-a", endpoint=endpoint,
            capability_id="lookup", operation_id="lookup", operation_version="1.0",
            timeout_seconds=TIMEOUT,
        )
        config = EndpointConfig(**settings, enable_items=True) if offer else EndpointConfig(**settings)
        try:
            router = await RouterInstance.create_from_config(config)
        except RuntimeError as error:
            assert not expect_ready and "failed before Ready" in str(error), error
            return {}

        try:
            assert expect_ready and router.is_ready()
            invocation_ids = await check_calls(router, mode, sequence_error)
        finally:
            await asyncio.wait_for(router.close(), TIMEOUT)
        assert not router.is_ready(), "router remained ready after close"
        return invocation_ids

    await run_fixture(fixture_args, check_router)


async def main():
    for offer in (False, True):
        for select in (False, True):
            await check_case("items", offer=offer, select=select)
        for mode in ("unary", "events"):
            await check_case(mode, offer=offer)
    print(
        "Node/gRPC items: negotiated JSON items and terminal, "
        "invalid negotiation rejected, legacy unary/events preserved"
    )
    for sequence_error in ("gap", "duplicate", "out-of-order"):
        await check_case("items", offer=True, select=True, sequence_error=sequence_error)
        print(f"Node/gRPC items {sequence_error}: accepted prefix, invocation error, healthy neighbor, close")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run this smoke with assertions enabled (without -O).")
    asyncio.run(main())
