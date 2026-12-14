"""Run with the installed wheel in a clean environment, from the repo root:

    cargo build --locked -p router-python --example routed_module
    <wheel-venv-python> -I python/examples/run_routed_smoke.py \
        target/debug/examples/routed_module

On Windows, pass the .exe path. The peers generate ephemeral TLS identities.
"""

import argparse
import asyncio
from collections import Counter
from contextlib import asynccontextmanager
from dataclasses import replace
import json
import os
from pathlib import Path
import secrets
import tempfile

from router_native import (
    HostEntrypointConfig,
    RemoteModule,
    RemoteModuleConfig,
    RootHandle,
    RouteConfig,
    RoutedRouter,
    RoutedRouterConfig,
    RoutedTlsConfig,
)


TIMEOUT = 10
SHUTDOWN_TIMEOUT = 20
ROUTE_ID = "source-to-target"
QUERY = {"query": "hello from Python"}
NO_DIAGNOSTIC_LOSSES = dict.fromkeys(("evicted", "rejected", "rate_limited", "unavailable"), 0)


class PeerEvents:
    def __init__(self):
        self.events = []
        self.condition = asyncio.Condition()
        self.eof = False

    async def read(self, stdout):
        async for line in stdout:
            async with self.condition:
                self.events.append(line.decode("ascii").strip())
                self.condition.notify_all()
        async with self.condition:
            self.eof = True
            self.condition.notify_all()

    async def wait_for(self, event, *, count=1):
        async def observe():
            async with self.condition:
                await self.condition.wait_for(
                    lambda: self.events.count(event) >= count or self.eof or "fixture_error" in self.events
                )

        try:
            await asyncio.wait_for(observe(), TIMEOUT)
        except TimeoutError as error:
            raise AssertionError(f"missing {event!r}: {self.events}") from error
        assert self.events.count(event) >= count, (event, self.events)

    def expect(self, *events):
        assert Counter(self.events) == Counter(events), self.events


@asynccontextmanager
async def peer(executable, directory, role, module_id, operation, host, *, behavior=None):
    directory.mkdir()
    token = secrets.token_urlsafe(24)
    process = await asyncio.create_subprocess_exec(
        str(executable), role, str(directory),
        *([behavior] if behavior else []),
        env=os.environ | {"ROUTER_TEST_BEARER_TOKEN": token},
        stdout=asyncio.subprocess.PIPE,
    )
    reader = None
    try:
        announcement = await asyncio.wait_for(process.stdout.readline(), TIMEOUT)
        assert announcement.strip().isdigit(), f"{role} fixture did not announce a port"
        port = int(announcement)
        events = PeerEvents()
        reader = asyncio.create_task(events.read(process.stdout))
        config = dict(
            module_id=module_id,
            endpoint=f"grpcs://{host}:{port}",
            capability_id=operation,
            operation_id=operation,
            credential_ref=f"test/{module_id}/{secrets.token_hex(8)}",
            bearer_token=token,
            ca_pem=(directory / "cert.pem").read_text(encoding="ascii"),
        )
        yield config, events
    finally:
        if process.returncode is None:
            try:
                process.kill()
            except ProcessLookupError:
                pass
        if reader is not None:
            await asyncio.wait_for(reader, TIMEOUT)
        await asyncio.wait_for(process.wait(), TIMEOUT)


async def create(source, target):
    source_settings = dict(source)
    target_settings = dict(target)
    source_token = source_settings.pop("bearer_token")
    target_token = target_settings.pop("bearer_token")
    return await asyncio.wait_for(
        RoutedRouter.create_from_config(
            RoutedRouterConfig(
                source=RemoteModuleConfig(**source_settings),
                target=RemoteModuleConfig(**target_settings),
                route_id=ROUTE_ID, timeout_seconds=TIMEOUT,
            ),
            source_bearer_token=source_token, target_bearer_token=target_token,
        ),
        TIMEOUT + SHUTDOWN_TIMEOUT,
    )


async def read_terminal(call, outcome, cause, execution, *, expect_cancel_pending=False):
    if expect_cancel_pending:
        update = await asyncio.wait_for(call.next_update(), TIMEOUT)
        assert update["type"] == "lifecycle" and update["invocation_id"] == call.invocation_id, update
        assert update["action"].startswith("CancelPending"), update
    terminal = await asyncio.wait_for(call.next_update(), TIMEOUT)
    assert terminal["type"] == "terminal", terminal
    assert terminal["invocation_id"] == call.invocation_id, terminal
    # The installed facade exposes the native lowercased enum names.
    assert (terminal["outcome"], terminal["cause"], terminal["execution"]) == (
        outcome, cause, execution,
    ), terminal
    assert await asyncio.wait_for(call.next_update(), TIMEOUT) == {
        "type": "closed", "invocation_id": call.invocation_id,
    }
    return terminal


async def check_route(source, target, a, b):
    router = await create(source, target)
    try:
        await assert_routed_invocation(router)
    finally:
        await asyncio.wait_for(router.close(), SHUTDOWN_TIMEOUT)
    await asyncio.gather(a.wait_for("closed"), b.wait_for("closed"))


async def assert_routed_invocation(router):
    call = await asyncio.wait_for(router.invoke(QUERY), TIMEOUT)
    terminal = await read_terminal(call, "succeeded", None, "completed")
    result = terminal["result"]
    assert result["peer"] == "module-a", result
    child = result["routed"]
    assert child["peer"] == "module-b", child
    assert child["input"] == {"delegated": QUERY["query"]}, child
    assert child["parent_id"] == call.invocation_id, child
    assert child["child_id"] not in ("", call.invocation_id, "fixture-route-request"), child


def tls_config(source, target, *route_free):
    tokens = {}
    modules = []
    # The host entrypoint is deliberately not the first module.
    for settings in (target, source, *route_free):
        settings = dict(settings)
        tokens[settings["credential_ref"]] = settings.pop("bearer_token")
        modules.append(RemoteModuleConfig(**settings))
    config = RoutedTlsConfig(
        modules=modules,
        routes=[RouteConfig(
            route_id=ROUTE_ID,
            source_module=source["module_id"], source_operation=source["operation_id"],
            target_module=target["module_id"], target_capability=target["capability_id"],
            target_operation=target["operation_id"],
        )],
        host=HostEntrypointConfig(
            module_id=source["module_id"], capability_id=source["capability_id"],
            operation_id=source["operation_id"], operation_version="1.0",
        ),
        timeout_seconds=TIMEOUT * 2,
    )
    return config, tokens


async def create_tls(config, tokens):
    return await asyncio.wait_for(
        RoutedRouter.create_from_tls_config(config, bearer_tokens=tokens),
        TIMEOUT * 2 + SHUTDOWN_TIMEOUT,
    )


async def expect_tls_error(config, tokens, error_type, message):
    try:
        router = await create_tls(config, tokens)
    except error_type as error:
        assert message in str(error), str(error)
        assert all(reference not in str(error) for reference in tokens), str(error)
        assert all(token not in str(error) for token in tokens.values()), str(error)
    else:
        await asyncio.wait_for(router.close(), SHUTDOWN_TIMEOUT)
        raise AssertionError("invalid TLS collection was published")


async def check_tls_collection(executable, directory, case):
    connected = ("connect", "authenticated", "ready", "closed")
    async with (
        peer(executable, directory / "source", "source", "module-a", "delegate", "localhost")
        as (source, a),
        peer(executable, directory / "target", "target", "module-b", "lookup", "127.0.0.1")
        as (target, b),
        peer(executable, directory / "route-free", "route-free", "module-c", "lookup", "[::1]",
             behavior="fail-ready" if case == "failed_ready" else None) as (route_free, c),
    ):
        config, tokens = tls_config(source, target, route_free)
        if case == "pre_connect_rejection":
            duplicate = replace(config, modules=(*config.modules, config.modules[0]))
            await expect_tls_error(duplicate, tokens, ValueError, "distinct module IDs")
            duplicate_route = replace(config, routes=config.routes * 2)
            await expect_tls_error(duplicate_route, tokens, ValueError, "invalid routed module or route")
            invalid_route = replace(config, routes=(replace(config.routes[0], target_module="missing"),))
            await expect_tls_error(invalid_route, tokens, ValueError, "route references")
            invalid_host = replace(config, host=replace(config.host, operation_id="missing"))
            await expect_tls_error(invalid_host, tokens, ValueError, "host entrypoint is not configured")
            missing = dict(tokens)
            del missing[route_free["credential_ref"]]
            await expect_tls_error(config, missing, ValueError, "missing bearer token")
            expected = ((), (), ())
        elif case == "failed_ready":
            startup = asyncio.create_task(expect_tls_error(config, tokens, RuntimeError, "failed before Ready"))
            try:
                await asyncio.gather(a.wait_for("ready"), b.wait_for("ready"), c.wait_for("ready_withheld"))
                assert not startup.done()
                assert all("closed" not in events.events for events in (a, b, c))
                (directory / "route-free" / "fail-ready").touch()
                await asyncio.wait_for(startup, SHUTDOWN_TIMEOUT)
            finally:
                if not startup.done():
                    startup.cancel()
                    await asyncio.gather(startup, return_exceptions=True)
            expected = (connected, connected, ("connect", "authenticated", "ready_withheld", "ready_failed", "closed"))
        elif case == "host_version_mismatch":
            wrong_version = replace(config, host=replace(config.host, operation_version="2.0"))
            await expect_tls_error(wrong_version, tokens, ValueError, "version does not match")
            expected = (connected, connected, connected)
        else:
            router = await create_tls(config, tokens)
            try:
                await assert_routed_invocation(router)
            finally:
                await asyncio.wait_for(router.close(), SHUTDOWN_TIMEOUT)
            expected = (
                (*connected, "invocation", "route_request", "route_response", "terminal"),
                (*connected, "invocation", "terminal"),
                connected,
            )
        if case != "pre_connect_rejection":
            # Observe closure from each peer before terminating any listener.
            await asyncio.gather(*(events.wait_for("closed") for events in (a, b, c)))
    for events, milestones in zip((a, b, c), expected, strict=True):
        events.expect(*milestones)


async def check_wrong_target_name(source, target, _a, _b):
    # Trust B's certificate, which in this run is issued only for A's TLS name.
    try:
        router = await create(source, target)
    except RuntimeError as error:
        assert "TLS connection failed" in str(error), "unexpected startup failure"
        assert all(
            config[key] not in str(error)
            for config in (source, target)
            for key in ("bearer_token", "credential_ref")
        ), "TLS startup error exposed credential material"
    else:
        await asyncio.wait_for(router.close(), SHUTDOWN_TIMEOUT)
        raise AssertionError("target with mismatched TLS identity admitted")


async def expect_invoke_rejected(router, message):
    try:
        await asyncio.wait_for(router.invoke(QUERY), TIMEOUT)
    except RuntimeError as error:
        assert message in str(error), str(error)
    else:
        raise AssertionError("router admitted a host invocation")


async def check_partial_startup(source, target, a, b):
    router = RoutedRouter(RemoteModule(**source), RemoteModule(**target), ROUTE_ID)
    # Cancel explicitly after both protocol milestones, not on a wall-clock race.
    startup = asyncio.create_task(router.connect(timeout_seconds=TIMEOUT * 3))
    try:
        await asyncio.gather(a.wait_for("ready"), b.wait_for("ready_withheld"))
        assert not startup.done()
        assert all("closed" not in events.events for events in (a, b)), (a.events, b.events)
        await expect_invoke_rejected(router, "not ready")
        assert startup.cancel(), "startup completed without B Ready"
        try:
            await asyncio.wait_for(startup, TIMEOUT)
        except asyncio.CancelledError:
            pass
        else:
            raise AssertionError("startup cancellation returned successfully")
        # Observe the rollback while the Router and both listeners are still alive.
        await asyncio.gather(a.wait_for("closed"), b.wait_for("closed"))
        await expect_invoke_rejected(router, "not ready")
    finally:
        try:
            await asyncio.wait_for(router.close(), SHUTDOWN_TIMEOUT)
        finally:
            await asyncio.wait_for(asyncio.gather(startup, return_exceptions=True), TIMEOUT)


async def check_cancel(source, target, a, b):
    router = await create(source, target)
    try:
        call = await asyncio.wait_for(router.invoke(QUERY), TIMEOUT)
        await a.wait_for("waiting_for_cancel")
        await asyncio.wait_for(call.cancel(), TIMEOUT)
        cancel_event = f"cancel {call.invocation_id}"
        await a.wait_for(cancel_event)
        await read_terminal(call, "cancelled", "moduleerror", "notapplicable", expect_cancel_pending=True)
    finally:
        await asyncio.wait_for(router.close(), SHUTDOWN_TIMEOUT)
    await asyncio.gather(a.wait_for("closed"), b.wait_for("closed"))
    return (cancel_event,)


async def check_target_disconnect(source, target, a, b):
    router = await create(source, target)
    try:
        call = await asyncio.wait_for(router.invoke(QUERY), TIMEOUT)
        await b.wait_for("disconnect_after_invocation")
        terminal = await read_terminal(call, "unknown", "transportlost", "possiblystarted")
        assert terminal["result"] is None and not terminal["retry_hint"], terminal
        await expect_invoke_rejected(router, "no longer serving")
    finally:
        await asyncio.wait_for(router.close(), SHUTDOWN_TIMEOUT)
    await asyncio.gather(a.wait_for("closed"), b.wait_for("closed"))


async def check_wrong_runtime(source, target, a, b):
    router = await create(source, target)
    try:
        call = await asyncio.wait_for(router.invoke(QUERY), TIMEOUT)
        terminal = await read_terminal(call, "failed", "permissiondenied", "notstarted")
        assert terminal["result"] is None, terminal
    finally:
        await asyncio.wait_for(router.close(), SHUTDOWN_TIMEOUT)
    await asyncio.gather(a.wait_for("closed"), b.wait_for("closed"))


async def root_terminal(router, handle):
    async with asyncio.timeout(TIMEOUT):
        while True:
            status = await router.root_status(handle)
            if status["outcome"] is not None:
                assert status["outcome"]["invocation_id"] == handle.invocation_id, status
                return status
            await asyncio.sleep(0.01)


async def check_root_handles(source, target, a, b):
    config, tokens = tls_config(source, target)
    router = await create_tls(replace(config, diagnostics_capacity=32), tokens)
    try:
        for timeout in (0, float("nan"), 5.01):
            try:
                await router.start_root(QUERY, timeout_seconds=timeout)
            except ValueError:
                pass
            else:
                raise AssertionError("invalid root timeout admitted")

        held = await router.start_root({"query": "hold"})
        assert isinstance(held, RootHandle)
        await a.wait_for("root_held")
        assert await router.root_status(held) == {"state": "running", "outcome": None}
        foreign = await create_tls(config, tokens)
        try:
            for operation in (foreign.root_status, foreign.cancel_root):
                try:
                    await operation(held)
                except RuntimeError as error:
                    assert "another owner" in str(error), error
                else:
                    raise AssertionError("foreign root handle accepted")
        finally:
            await foreign.close()

        routed = await router.start_root(QUERY)
        assert len({getattr(root, field) for root in (held, routed)
                    for field in ("runtime_id", "task_id", "invocation_id")}) == 6
        try:
            await router.root_status(held.runtime_id)
        except TypeError:
            pass
        else:
            raise AssertionError("a runtime ID was accepted as a root handle")
        success = await root_terminal(router, routed)
        assert success["state"] == "succeeded", success
        result = success["outcome"]["result"]["routed"]
        assert result["input"] == {"delegated": QUERY["query"]}, result
        assert result["parent_id"] == routed.invocation_id, result
        assert await router.root_status(held) == {"state": "running", "outcome": None}

        await router.cancel_root(held)
        cancelled = await root_terminal(router, held)
        assert cancelled["state"] == "cancelled", cancelled
        await router.cancel_root(held)
        assert await router.root_status(held) == cancelled
        assert await router.root_status(routed) == success
        await assert_routed_invocation(router)
        records = [event for event in router.drain_diagnostics()["events"]
                   if event["category"] == "routed_invocation"]
        routed_parents = [event["parent_invocation_id"] for event in records
                          if event["kind"] == "route_enqueued"]
        assert routed_parents.count(routed.invocation_id) == 1
        # The held root never routed. Cancelling it must not invent a routed record.
        assert all(held.invocation_id not in (event.get("parent_invocation_id"),
                                              event.get("invocation_id"))
                   for event in records)
    finally:
        await asyncio.wait_for(router.close(), SHUTDOWN_TIMEOUT)
    await asyncio.gather(a.wait_for("closed", count=2), b.wait_for("closed", count=2))
    return (f"cancel {held.invocation_id}",)


async def check_typed_root_diagnostics(executable, directory, capacity):
    marker = "typed-root-diagnostics-payload-canary"
    async with (
        peer(executable, directory / "source", "source", "module-a", "delegate", "localhost",
             behavior="routed-diagnostics") as (source, a),
        peer(executable, directory / "target", "target", "module-b", "lookup", "127.0.0.1",
             behavior="routed-diagnostics") as (target, b),
    ):
        config, tokens = tls_config(source, target)
        router = await create_tls(replace(config, diagnostics_capacity=capacity), tokens)
        snapshots = []

        def drain(*, evicted):
            snapshot = router.drain_diagnostics()
            assert set(snapshot) == {"events", "losses"}
            assert len(snapshot["events"]) <= capacity
            assert snapshot["losses"] == dict(NO_DIAGNOSTIC_LOSSES, evicted=evicted)
            assert router.drain_diagnostics() == {"events": [], "losses": snapshot["losses"]}
            snapshots.append(snapshot)
            return snapshot["events"]

        try:
            # The same two-session startup fills a single shared queue. Use the
            # observed startup eviction count as the baseline for per-root deltas.
            startup = router.drain_diagnostics()
            snapshots.append(startup)
            evicted = startup["losses"]["evicted"]
            assert startup["losses"] == dict(NO_DIAGNOSTIC_LOSSES, evicted=evicted)
            assert (evicted > 0) == (capacity == 1)
            assert len(startup["events"]) <= capacity
            assert router.drain_diagnostics() == {"events": [], "losses": startup["losses"]}
            target_generation, = [event.split()[1] for event in b.events
                                  if event.startswith("ready_generation ")]
            target_connection = None
            if capacity > 1:
                target_connection, = [event["connection_id"] for event in startup["events"]
                                      if event["kind"] == "generation_ready"
                                      and event["generation_id"] == target_generation]

            roots = []
            target_invocations = []
            for state, public_facts, diagnostic_facts in (
                ("failed", ("failed", "moduleerror", "completed"), ("failed", "module_error", "completed")),
                ("succeeded", ("succeeded", None, "completed"), ("succeeded", None, "completed")),
                ("failed", ("failed", "permissiondenied", "notstarted"), None),
            ):
                root = await asyncio.wait_for(router.start_root({"query": marker}), TIMEOUT)
                roots.append(root)
                status = await root_terminal(router, root)
                assert status["state"] == state
                outcome = status["outcome"]
                assert tuple(outcome[key] for key in ("outcome", "cause", "execution")) == public_facts
                assert await router.root_status(root) == status

                if diagnostic_facts is None:
                    # A well-formed request with the wrong runtime is refused
                    # before target dispatch. No edge or terminal is fabricated.
                    assert outcome["result"] is None
                    assert drain(evicted=evicted) == []
                    continue
                if state == "failed":
                    assert outcome["result"] is None
                    target_id, = [event.split()[1] for event in b.events
                                  if event.startswith("failed_invocation ")]
                else:
                    result = outcome["result"]["routed"]
                    assert result["input"] == {"delegated": marker}
                    assert result["parent_id"] == root.invocation_id
                    target_id = result["child_id"]
                assert target_id.startswith("router-route-")
                target_invocations.append(target_id)

                evicted += int(capacity == 1)
                events = drain(evicted=evicted)
                if target_connection is None:
                    target_connection = events[-1]["connection_id"]
                common = {"category": "routed_invocation", "connection_id": target_connection,
                          "invocation_id": target_id}
                edge = dict(common, kind="route_enqueued", parent_invocation_id=root.invocation_id)
                terminal = dict(common, kind="routed_invocation_terminal", terminal=dict(zip(
                    ("outcome", "cause", "execution"), diagnostic_facts, strict=True,
                )))
                assert events == ([terminal] if capacity == 1 else [edge, terminal])

            assert len(set(target_invocations + [root.invocation_id for root in roots])) == 5
            assert b.events.count("invocation") == 2
            await a.wait_for("route_denied")
        finally:
            await asyncio.wait_for(router.close(), SHUTDOWN_TIMEOUT)
        await asyncio.gather(a.wait_for("closed"), b.wait_for("closed"))

        after_close = router.drain_diagnostics()
        assert 0 < len(after_close["events"]) <= capacity
        assert all(event["category"] != "routed_invocation" for event in after_close["events"])
        assert after_close["losses"]["evicted"] >= evicted
        assert router.drain_diagnostics() == {"events": [], "losses": after_close["losses"]}
        exported = json.dumps([*snapshots, after_close])
        for canary in (marker, "fixture-route-request", "fixture-unowned-runtime", "fixture-private-"):
            assert canary not in exported, canary
        for settings in (source, target):
            for field in ("bearer_token", "credential_ref", "endpoint", "ca_pem"):
                assert settings[field] not in exported, field


async def check_root_source_disconnect(source, target, a, b):
    router = await create(source, target)
    try:
        root = await router.start_root(QUERY)
        await a.wait_for("closed")
        status = await root_terminal(router, root)
        assert status["state"] == "unknown", status
        outcome = status["outcome"]
        assert (outcome["cause"], outcome["execution"]) == ("transportlost", "possiblystarted"), outcome
        await expect_invoke_rejected(router, "no longer serving")
        assert await router.root_status(root) == status
    finally:
        await asyncio.wait_for(router.close(), SHUTDOWN_TIMEOUT)
    await b.wait_for("closed")


async def smoke(executable):
    connected = ("connect", "authenticated", "ready", "closed")
    invoked = (*connected, "invocation", "terminal")
    routed = (*invoked, "route_request", "route_response")
    cases = (
        (check_route, None, None, routed, invoked),
        (check_wrong_target_name, None, "wrong-name", None, ()),
        (check_partial_startup, None, "withhold-ready", connected,
         ("connect", "authenticated", "ready_withheld", "closed")),
        (check_cancel, "cancel-then-route", None, (*routed, "waiting_for_cancel", "route_denied"),
         connected),
        (check_target_disconnect, "report-disconnect", "disconnect-on-invocation", routed,
         (*connected, "invocation", "disconnect_after_invocation")),
        (check_wrong_runtime, "wrong-runtime", None, (*routed, "route_denied"), connected),
        (check_root_handles, "concurrent-roots", "concurrent-roots",
         (*routed, *routed, "invocation", "root_held", "terminal"), (*invoked, *invoked)),
        (check_root_source_disconnect, "disconnect-on-invocation", None,
         (*connected, "invocation", "disconnect_after_invocation"), connected),
    )
    for check, source_behavior, target_behavior, source_expected, target_expected in cases:
        with tempfile.TemporaryDirectory(prefix="rn-routed-") as temporary:
            directory = Path(temporary)
            async with (
                peer(executable, directory / "source", "source", "module-a", "delegate", "localhost",
                     behavior=source_behavior) as (source, a),
                peer(executable, directory / "target", "target", "module-b", "lookup", "127.0.0.1",
                     behavior=target_behavior) as (target, b),
            ):
                extra = await check(source, target, a, b)
            if source_expected is None:
                assert "invocation" not in a.events and "fixture_error" not in a.events, a.events
            else:
                a.expect(*source_expected, *(extra or ()))
            b.expect(*target_expected)
        print(f"Installed wheel: {check.__name__} passed", flush=True)
    for case in ("route", "pre_connect_rejection", "failed_ready", "host_version_mismatch"):
        with tempfile.TemporaryDirectory(prefix="rn-tls-set-") as temporary:
            await check_tls_collection(executable, Path(temporary), case)
        print(f"Installed wheel: TLS collection {case} passed", flush=True)
    for capacity in (32, 1):
        with tempfile.TemporaryDirectory(prefix="rn-root-diagnostics-") as temporary:
            await check_typed_root_diagnostics(executable, Path(temporary), capacity)
        print(f"Installed wheel: typed root diagnostics (capacity {capacity}) passed", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path, help="path to the routed_module example executable")
    asyncio.run(smoke(parser.parse_args().fixture.resolve(strict=True)))
