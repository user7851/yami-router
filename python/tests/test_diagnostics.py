import asyncio
import json
import os
from pathlib import Path

import pytest

from router_native import RemoteModule, RoutedRouter, RouterInstance


LOOPBACK = ("module-a", "http://127.0.0.1:1", "lookup", "lookup", "1.0")
NO_LOSSES = dict.fromkeys(("evicted", "rejected", "rate_limited", "unavailable"), 0)


def test_disabled_and_empty_are_distinct():
    assert RouterInstance.from_endpoint(*LOOPBACK).drain_diagnostics() is None
    router = RouterInstance.from_endpoint(*LOOPBACK, diagnostics_capacity=10_000)
    assert router.drain_diagnostics() == {"events": [], "losses": NO_LOSSES}
    asyncio.run(router.close())
    assert router.drain_diagnostics() == {"events": [], "losses": NO_LOSSES}


@pytest.mark.parametrize("capacity", [0, 10_001])
def test_capacity_validated_before_io(capacity):
    with pytest.raises(ValueError, match="capacity must be between 1 and 10000"):
        RouterInstance.from_endpoint(*LOOPBACK, diagnostics_capacity=capacity)


@pytest.fixture
def tls_fixture(monkeypatch):
    executable = os.environ.get("ROUTER_TEST_ROUTED_MODULE")
    if not executable:
        pytest.skip("set ROUTER_TEST_ROUTED_MODULE to the built routed_module executable")
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[1] / "examples"))
    import run_routed_smoke as fixture

    return Path(executable).resolve(strict=True), fixture


def test_single_tls_generation(tls_fixture, tmp_path):
    executable, fixture = tls_fixture

    async def run():
        async with fixture.peer(
            executable, tmp_path / "source", "source", "module-a", "delegate", "localhost",
            behavior="report-generation",
        ) as (source, peer):
            router = await asyncio.wait_for(RouterInstance.create_remote_tls(
                **source, operation_version="1.0", diagnostics_capacity=16,
                timeout_seconds=fixture.TIMEOUT,
            ), fixture.TIMEOUT + fixture.SHUTDOWN_TIMEOUT)
            try:
                assert router.is_ready()
            finally:
                await asyncio.wait_for(router.close(), fixture.SHUTDOWN_TIMEOUT)
            await peer.wait_for("closed")
            snapshot = router.drain_diagnostics()
            assert_ready_generations(snapshot, peer)
            assert router.drain_diagnostics() == {"events": [], "losses": snapshot["losses"]}

    asyncio.run(run())


def assert_ready_generations(snapshot, *peers):
    expected = {
        event.split()[1] for peer in peers for event in peer.events
        if event.startswith("ready_generation ")
    }
    ready = [event for event in snapshot["events"] if event["kind"] == "generation_ready"]
    assert len(expected) == len(ready) == len(peers)
    assert {event["generation_id"] for event in ready} == expected
    by_connection = {event["connection_id"]: event["generation_id"] for event in ready}
    assert len(by_connection) == len(peers)
    for event in snapshot["events"]:
        if event["category"] != "routed_invocation":
            assert event["generation_id"] == by_connection[event["connection_id"]]


@pytest.mark.parametrize("capacity", [None, 16, 1])
def test_routed_tls_diagnostics(tls_fixture, tmp_path, capacity):
    executable, fixture = tls_fixture
    payload_marker = "diagnostics-synthetic-payload-marker"

    async def run():
        async with (
            fixture.peer(
                executable, tmp_path / "source", "source", "module-a", "delegate", "localhost",
                behavior="report-generation",
            ) as (source, source_peer),
            fixture.peer(
                executable, tmp_path / "target", "target", "module-b", "lookup", "127.0.0.1",
                behavior="report-generation",
            ) as (target, target_peer),
        ):
            # Exercise the original default signature as well as both opt-in capacities.
            options = {} if capacity is None else {"diagnostics_capacity": capacity}
            router = RoutedRouter(
                RemoteModule(**source), RemoteModule(**target), fixture.ROUTE_ID, **options,
            )
            empty = None if capacity is None else {"events": [], "losses": NO_LOSSES}
            assert router.drain_diagnostics() == empty
            try:
                await asyncio.wait_for(router.connect(fixture.TIMEOUT), fixture.TIMEOUT)
                call = await asyncio.wait_for(router.invoke({"query": payload_marker}), fixture.TIMEOUT)
                terminal = await fixture.read_terminal(call, "succeeded", None, "completed")
                assert terminal["result"]["routed"]["input"] == {"delegated": payload_marker}
                if capacity == 1:
                    during_call = router.drain_diagnostics()
                    event, = during_call["events"]
                    assert event["kind"] == "routed_invocation_terminal"
                    assert event["invocation_id"] == terminal["result"]["routed"]["child_id"]
                    assert during_call["losses"]["evicted"] > 0
            finally:
                await asyncio.wait_for(router.close(), fixture.SHUTDOWN_TIMEOUT)
            await asyncio.gather(source_peer.wait_for("closed"), target_peer.wait_for("closed"))
            snapshot = router.drain_diagnostics()
            if capacity is None:
                assert snapshot is None
                return

            if capacity == 1:
                assert len(snapshot["events"]) == 1  # A per-session queue would expose two.
                assert snapshot["losses"]["evicted"] > 0
            else:
                assert_ready_generations(snapshot, source_peer, target_peer)
            assert set(snapshot) == {"events", "losses"}
            assert set(snapshot["losses"]) == set(NO_LOSSES)
            for event in snapshot["events"]:
                if event["category"] == "routed_invocation":
                    continue  # The causal test checks these fields exactly.
                assert {"category", "kind", "connection_id", "generation_id"} <= event.keys()
                assert event.keys() <= {
                    "category", "kind", "connection_id", "generation_id", "invocation_id",
                }
            exported = json.dumps(snapshot)
            assert payload_marker not in exported
            for configuration in (source, target):
                for key in ("bearer_token", "credential_ref", "endpoint", "ca_pem"):
                    assert configuration[key] not in exported, key
            assert router.drain_diagnostics() == {"events": [], "losses": snapshot["losses"]}

    asyncio.run(run())


def test_routed_causal_diagnostics(tls_fixture, tmp_path, capfd):
    executable, fixture = tls_fixture
    payload_marker = "diagnostics-causal-payload-canary"

    async def run():
        async with (
            fixture.peer(
                executable, tmp_path / "source", "source", "module-a", "delegate", "localhost",
                behavior="routed-diagnostics",
            ) as (source, source_peer),
            fixture.peer(
                executable, tmp_path / "target", "target", "module-b", "lookup", "127.0.0.1",
                behavior="routed-diagnostics",
            ) as (target, target_peer),
        ):
            router = RoutedRouter(
                RemoteModule(**source), RemoteModule(**target), fixture.ROUTE_ID,
                diagnostics_capacity=32,
            )
            try:
                await asyncio.wait_for(router.connect(fixture.TIMEOUT), fixture.TIMEOUT)
                before_calls = router.drain_diagnostics()
                failed = await asyncio.wait_for(router.invoke({"query": payload_marker}), fixture.TIMEOUT)
                terminal = await fixture.read_terminal(failed, "failed", "moduleerror", "completed")
                assert terminal["message"] is None

                succeeded = await asyncio.wait_for(router.invoke({"query": payload_marker}), fixture.TIMEOUT)
                terminal = await fixture.read_terminal(succeeded, "succeeded", None, "completed")
                result = terminal["result"]["routed"]
                assert result["input"] == {"delegated": payload_marker}
                assert result["parent_id"] == succeeded.invocation_id

                denied = await asyncio.wait_for(router.invoke({"query": payload_marker}), fixture.TIMEOUT)
                await fixture.read_terminal(denied, "failed", "permissiondenied", "notstarted")
                snapshot = router.drain_diagnostics()
                assert snapshot["losses"] == before_calls["losses"]
                assert router.drain_diagnostics() == {"events": [], "losses": snapshot["losses"]}
            finally:
                await asyncio.wait_for(router.close(), fixture.SHUTDOWN_TIMEOUT)
            await asyncio.gather(source_peer.wait_for("closed"), target_peer.wait_for("closed"))
            target_generation, = [
                event.split()[1] for event in target_peer.events
                if event.startswith("ready_generation ")
            ]
            target_connection, = [
                event["connection_id"] for event in before_calls["events"]
                if event["kind"] == "generation_ready" and event["generation_id"] == target_generation
            ]
            failed_edge, failed_terminal, success_edge, success_terminal = [
                event for event in snapshot["events"] if event["category"] == "routed_invocation"
            ]
            failed_id, = [
                event.split()[1] for event in target_peer.events
                if event.startswith("failed_invocation ")
            ]
            success_id = result["child_id"]
            all_ids = {failed.invocation_id, succeeded.invocation_id, denied.invocation_id,
                       failed_id, success_id}
            assert len(all_ids) == 5
            for parent, child, edge, terminal, outcome, cause in (
                (failed, failed_id, failed_edge, failed_terminal, "failed", "module_error"),
                (succeeded, success_id, success_edge, success_terminal, "succeeded", None),
            ):
                correlation = {
                    "category": "routed_invocation",
                    "connection_id": target_connection,
                    "invocation_id": child,
                }
                assert child.startswith("router-route-")
                assert edge == dict(correlation, kind="route_enqueued", parent_invocation_id=parent.invocation_id)
                assert terminal == dict(
                    correlation, kind="routed_invocation_terminal",
                    terminal={"outcome": outcome, "cause": cause, "execution": "completed"},
                )
            routed_records = [failed_edge, failed_terminal, success_edge, success_terminal]
            assert target_generation not in json.dumps(routed_records)
            assert target_peer.events.count("invocation") == 2
            captured = capfd.readouterr()
            exported = "\n".join([
                json.dumps([before_calls, snapshot, router.drain_diagnostics()]),
                captured.out, captured.err, *source_peer.events, *target_peer.events,
            ])
            for marker in (
                payload_marker, source["bearer_token"], target["bearer_token"],
                source["credential_ref"], target["credential_ref"],
                "fixture-route-request", "fixture-unowned-runtime", "fixture-private-",
            ):
                assert marker not in exported

    asyncio.run(run())
