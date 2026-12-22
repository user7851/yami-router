"""Client-side checks shared by the independent ModuleLink fixtures."""

import argparse
import asyncio

TIMEOUT = 5


def output_mode_argument():
    parser = argparse.ArgumentParser(description="Run the installed-wheel loopback smoke.")
    scenario = parser.add_mutually_exclusive_group()
    scenario.add_argument("--events", action="store_true", help="run the two-call events scenario")
    scenario.add_argument(
        "--sequence-error", choices=("gap", "duplicate", "out-of-order"),
        help="run a B-06 event sequence rejection scenario",
    )
    scenario.add_argument(
        "--disconnect-after-dispatch", action="store_true",
        help="run the peer-disconnect-after-Invocation scenario",
    )
    args = parser.parse_args()
    # Both runners rely on this historical two-value contract. The Node-only
    # scenario reads its flag directly in that runner's entry point.
    return ("events" if args.events or args.sequence_error else "unary", args.sequence_error)


async def check_ready_and_rejection(router, output_mode):
    await router.connect(timeout_seconds=TIMEOUT)
    assert router.is_ready(), "Ack/Ready did not make the router ready"

    try:
        await router.invoke({"query": 42}, output_mode=output_mode)
    except ValueError as error:
        assert "schema" in str(error), error
    else:
        raise AssertionError("schema-invalid input did not raise ValueError")


async def check_completion(call, query):
    terminal = await call.next_update()
    assert terminal["type"] == "terminal", terminal
    assert terminal["invocation_id"] == call.invocation_id, terminal
    assert terminal["outcome"] == "succeeded" and terminal["cause"] is None, terminal
    assert terminal["execution"] == "completed", terminal
    assert terminal["result"] == {"ok": True, "echo": {"query": query}}, terminal
    closed = await call.next_update()
    assert closed == {"type": "closed", "invocation_id": call.invocation_id}, closed


async def check_event(call, query, step, sequence):
    update = await call.next_update()
    assert update == {
        "type": "event",
        "invocation_id": call.invocation_id,
        "sequence": sequence,
        "event_kind": "progress",
        "payload": {"query": query, "step": step},
    }, update


async def check_events_call(call, query, first_sequence):
    for step, sequence in enumerate(range(first_sequence, first_sequence + 2), start=1):
        await check_event(call, query, step, sequence)
    await check_completion(call, query)


async def check_sequence_rejection(call):
    await check_event(call, "alpha", 1, 7)
    await check_event(call, "alpha", 2, 8)
    await check_protocol_failure(call)


async def check_protocol_failure(call):
    terminal = await call.next_update()
    assert terminal["type"] == "terminal", terminal
    assert terminal["invocation_id"] == call.invocation_id, terminal
    assert terminal["outcome"] == "failed" and terminal["cause"] == "protocolerror", terminal
    assert terminal["execution"] == "possiblystarted" and terminal["result"] is None, terminal
    closed = await call.next_update()
    assert closed == {"type": "closed", "invocation_id": call.invocation_id}, closed


async def check_loopback(router, output_mode, sequence_error=None):
    await check_ready_and_rejection(router, output_mode)
    if output_mode == "unary":
        call = await router.invoke({"query": "hello"})  # Exercise the default mode.
        await check_completion(call, "hello")
        return {"hello": call.invocation_id}

    a, b = await asyncio.gather(
        router.invoke({"query": "alpha"}, output_mode="events"),
        router.invoke({"query": "beta"}, output_mode="events"),
    )
    assert a.invocation_id != b.invocation_id, a.invocation_id
    if sequence_error:
        await check_sequence_rejection(a)
    else:
        await check_events_call(a, "alpha", 7)
    await check_events_call(b, "beta", 20)
    if sequence_error:
        assert router.is_ready(), "invocation-scoped sequence rejection ended the session"
    return {"alpha": a.invocation_id, "beta": b.invocation_id}
