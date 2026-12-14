"""Run the installed native package against a separate Rust Connect fixture."""

import asyncio
from contextlib import AsyncExitStack
import errno
import json
import os
import pathlib
import secrets
import stat
import sys
import tempfile

from router_native import EndpointConfig, LocalProcessConfig, RemoteTlsConfig, RouterInstance
from router_native._router_native import RouterInstance as NativeRouterInstance


async def terminal(call):
    async def receive():
        while True:
            update = await call.next_update()
            assert update["invocation_id"] == call.invocation_id, update
            assert update["type"] != "closed", update
            if update["type"] == "terminal":
                return update

    return await asyncio.wait_for(receive(), timeout=5)


async def main(fixture: str) -> None:
    server = await asyncio.create_subprocess_exec(
        str(pathlib.Path(fixture).resolve()), "127.0.0.1:0", stdout=asyncio.subprocess.PIPE
    )
    try:
        address = (await asyncio.wait_for(server.stdout.readline(), 5)).decode().strip()
        config = dict(
            module_id="module-a", endpoint=f"http://{address}", capability_id="lookup",
            operation_id="lookup", operation_version="1.0", timeout_seconds=3,
        )
        try:
            await RouterInstance.create(**(config | {"operation_id": "unknown"}))
        except RuntimeError as error:
            assert "does not match configured operation" in str(error), error
        else:
            raise AssertionError("an unadvertised operation became Ready")

        instance = await RouterInstance.create_from_config(EndpointConfig(**config))
        try:
            assert instance.is_ready()
            await expect_error(
                instance.invoke({"query": "hello"}, output_mode="events"),
                ValueError, "does not advertise output_mode='events'",
            )
            try:
                await instance.invoke({"query": 42})
            except ValueError as error:
                assert "schema" in str(error), error
            else:
                raise AssertionError("invalid input was dispatched")

            call = await instance.invoke({"query": "hello"})
            result = await terminal(call)
            assert result["outcome"] == "succeeded", result
            assert result["result"] == {"ok": True, "echo": {"query": "hello"}}, result
            assert (await call.next_update())["type"] == "closed"

            call = await instance.invoke({"query": "cancel"})
            await call.cancel()
            assert (await terminal(call))["outcome"] == "cancelled"

            overflow = await instance.invoke({"query": "overflow"})
            # The fixture handles this call only after sending the overflow burst.
            assert (await terminal(await instance.invoke({"query": "hello"})))["outcome"] == "succeeded"
            try:
                await terminal(overflow)
            except RuntimeError as error:
                assert "overflowed" in str(error) and overflow.invocation_id in str(error), error
            else:
                raise AssertionError("queue overflow was not surfaced")

            call = await instance.invoke({"query": "disconnect"})
            assert (await terminal(call))["outcome"] == "unknown"
            assert (await call.next_update())["type"] == "closed"
        finally:
            await asyncio.wait_for(asyncio.gather(instance.close(), instance.close()), 5)
    finally:
        if server.returncode is None:
            server.terminate()
        try:
            await asyncio.wait_for(server.wait(), 5)
        except TimeoutError:
            server.kill()
            await asyncio.wait_for(server.wait(), 5)
    print("Installed wheel: Ready, schema rejection, success, cancellation, overflow, EOF, close")


async def expect_error(awaitable, kind, message):
    try:
        await asyncio.wait_for(awaitable, 5)
    except kind as error:
        assert message in str(error), error
        return error
    raise AssertionError(f"expected {kind.__name__}: {message}")


async def next_event(call, query, sequence, *, data=None, media_only=False):
    update = await asyncio.wait_for(call.next_update(), 5)
    expected = {
        "type": "event", "invocation_id": call.invocation_id, "sequence": sequence,
        "event_kind": "progress",
        "payload": None if media_only else {"step": sequence, "query": query},
    }
    if data is not None:
        expected["data"] = data
    assert update == expected, update


async def expect_closed(call):
    assert await asyncio.wait_for(call.next_update(), 5) == {
        "type": "closed", "invocation_id": call.invocation_id,
    }


async def next_terminal(call):
    update = await asyncio.wait_for(call.next_update(), 5)
    assert update["type"] == "terminal", update
    assert update["invocation_id"] == call.invocation_id, update
    return update


async def expect_fixture_line(server, expected):
    line = await asyncio.wait_for(server.stdout.readline(), 5)
    assert line.decode().strip() == expected, (expected, line)


async def handshake_close_smoke(fixture):
    server = await asyncio.create_subprocess_exec(
        str(pathlib.Path(fixture).resolve()), "127.0.0.1:0", "--withhold-ready",
        stdout=asyncio.subprocess.PIPE,
    )
    try:
        address = (await asyncio.wait_for(server.stdout.readline(), 5)).decode().strip()
        config = dict(
            module_id="module-a", endpoint=f"http://{address}", capability_id="lookup",
            operation_id="lookup", operation_version="1.0",
        )
        instance = RouterInstance(**config)
        startup = asyncio.create_task(instance.connect(timeout_seconds=30))
        try:
            await expect_fixture_line(server, "ready_withheld")
            assert not instance.is_ready()
            assert not startup.done()
            await asyncio.wait_for(instance.close(), 5)
            await expect_error(startup, RuntimeError, "closed during connect")
            await expect_fixture_line(server, "connect_closed")
            assert not instance.is_ready()
            await expect_error(instance.invoke({"query": "hello"}), RuntimeError, "instance is closed")
        finally:
            await asyncio.wait_for(instance.close(), 5)
            await asyncio.wait_for(asyncio.gather(startup, return_exceptions=True), 5)

    # Typed startup publishes the instance only after Ready/admission, so its
        # caller cancels startup rather than closing an unpublished instance.
        startup = asyncio.create_task(
            RouterInstance.create_from_config(EndpointConfig(**config, timeout_seconds=30))
        )
        try:
            await expect_fixture_line(server, "ready_withheld")
            assert not startup.done()
            startup.cancel()
            try:
                await asyncio.wait_for(startup, 5)
            except asyncio.CancelledError:
                pass
            else:
                raise AssertionError("cancelled create returned an instance")
            await expect_fixture_line(server, "connect_closed")
        finally:
            if not startup.done():
                startup.cancel()
            (result,) = await asyncio.wait_for(asyncio.gather(startup, return_exceptions=True), 5)
            if isinstance(result, RouterInstance):
                await asyncio.wait_for(result.close(), 5)
    finally:
        if server.returncode is None:
            server.kill()
        await asyncio.wait_for(server.wait(), 5)
    print("Installed wheel: close during Handshake and create cancellation release Connect")


async def events_smoke(fixture):
    server = await asyncio.create_subprocess_exec(
        str(pathlib.Path(fixture).resolve()), "127.0.0.1:0", "--events",
        stdout=asyncio.subprocess.PIPE,
    )
    try:
        address = (await asyncio.wait_for(server.stdout.readline(), 5)).decode().strip()
        endpoint = f"http://{address}"
        native = NativeRouterInstance.from_endpoint("module-a", endpoint, "lookup", "lookup", "1.0")
        try:
            native.invoke('{}', 'items')
        except ValueError as error:
            assert "output_mode='items'" in str(error), error
        else:
            raise AssertionError("native accepted items mode")
        finally:
            await asyncio.wait_for(native.close(), 5)

        instance = await RouterInstance.create(
            module_id="module-a", endpoint=endpoint, capability_id="lookup",
            operation_id="lookup", operation_version="1.0", timeout_seconds=3,
        )
        try:
            assert instance.is_ready()
            await expect_error(
                instance.invoke({"query": "hello"}),
                ValueError, "does not advertise output_mode='unary'",
            )
            await expect_error(
                instance.invoke({"query": 42}, output_mode="events"), ValueError, "schema",
            )

            async def invoke(query):
                return await instance.invoke({"query": query}, output_mode="events")

            first = await invoke("first")
            second = await invoke("second")
            assert first.invocation_id != second.invocation_id
            for sequence in range(1, 4):
                await next_event(first, "first", sequence)
                await next_event(second, "second", sequence)
            for call in (first, second):
                result = await next_terminal(call)
                assert result["outcome"] == "succeeded", result
                assert result["result"] == {"ok": True, "echo": {"query": "hello"}}, result
                await expect_closed(call)

            invalid = await invoke("bad-schema")
            await next_event(invalid, "bad-schema", 1)
            result = await next_terminal(invalid)
            assert (result["outcome"], result["cause"]) == ("failed", "protocolerror"), result
            await expect_closed(invalid)

            media = await invoke("media")
            await next_event(media, "media", 1)
            # The operation advertises no media, so core rejects the second event.
            result = await next_terminal(media)
            assert (result["outcome"], result["cause"]) == ("failed", "protocolerror"), result
            assert result["result"] is None, result
            await expect_closed(media)

            after_media = await invoke("after-media")
            assert after_media.invocation_id != media.invocation_id
            for sequence in range(1, 4):
                await next_event(after_media, "after-media", sequence)
            result = await next_terminal(after_media)
            assert result["outcome"] == "succeeded", result
            assert result["result"] == {"ok": True, "echo": {"query": "hello"}}, result
            await expect_closed(after_media)

            cancelled = await invoke("cancel")
            await next_event(cancelled, "cancel", 1)
            await asyncio.wait_for(cancelled.cancel(), 5)
            assert (await terminal(cancelled))["outcome"] == "cancelled"
            await expect_closed(cancelled)

            for query in ("full-queue", "overflow"):
                slow = await invoke(query)
                # The fixture finishes writing the burst before replying to the barrier call.
                assert (await terminal(await invoke("barrier")))["outcome"] == "succeeded"
                for sequence in range(1, 65):
                    await next_event(slow, query, sequence)
                if query == "full-queue":
                    assert (await next_terminal(slow))["outcome"] == "succeeded"
                else:
                    error = await expect_error(slow.next_update(), RuntimeError, "overflowed")
                    assert slow.invocation_id in str(error), error
                await expect_closed(slow)

            closing = await invoke("close")
            await next_event(closing, "close", 1)
            results = await asyncio.wait_for(
                asyncio.gather(instance.close(), instance.close(), instance.close()), 5,
            )
            assert results == [None, None, None], results
            assert not instance.is_ready()
            await asyncio.gather(
                expect_closed(closing), expect_fixture_line(server, "connect_closed"),
            )
            await expect_error(invoke("close"), RuntimeError, "instance is closed")
        finally:
            await asyncio.wait_for(instance.close(), 5)
    finally:
        if server.returncode is None:
            server.kill()
        await asyncio.wait_for(server.wait(), 5)
    print(
        "Installed wheel: ordered correlated events, descriptor/schema checks, unadvertised media "
        "rejection and recovery, cancellation, overflow, concurrent close while Ready"
    )


async def advertised_media_smoke(fixture):
    server = await asyncio.create_subprocess_exec(
        str(pathlib.Path(fixture).resolve()), "127.0.0.1:0", "--events-with-media",
        stdout=asyncio.subprocess.PIPE,
    )
    try:
        address = (await asyncio.wait_for(server.stdout.readline(), 5)).decode().strip()
        instance = await RouterInstance.create(
            module_id="module-a", endpoint=f"http://{address}", capability_id="lookup",
            operation_id="lookup", operation_version="1.0", timeout_seconds=3,
        )
        try:
            async def invoke(query):
                return await instance.invoke({"query": query}, output_mode="events")

            parts = [
                {
                    "media_kind": "binary", "media_type": "application/octet-stream",
                    "encoding": "identity", "length": 3, "inline_data": b"\x00\xff\x80",
                    "digest": {"algorithm": "sha-256", "value": b"\xa5" * 32},
                    "expires_unix_ms": 1_900_000_000_000,
                },
                {
                    "media_kind": "text", "media_type": "text/plain", "encoding": "utf-8",
                    "length": 5, "inline_data": b"caf\xc3\xa9", "digest": None,
                    "expires_unix_ms": 0,
                },
            ]
            for query in ("media", "media-only"):
                call = await invoke(query)
                await next_event(call, query, 1)
                await next_event(call, query, 2, data=parts, media_only=query == "media-only")
                await next_event(call, query, 3)
                result = await next_terminal(call)
                assert result["outcome"] == "succeeded", result
                await expect_closed(call)

            for query, cause in (("media-oversize", "resourceexhausted"),
                                 ("media-ref", "protocolerror")):
                call = await invoke(query)
                await next_event(call, query, 1)
                result = await next_terminal(call)
                assert (result["outcome"], result["cause"]) == ("failed", cause), result
                await expect_closed(call)
        finally:
            await asyncio.wait_for(instance.close(), 5)
    finally:
        if server.returncode is None:
            server.kill()
        await asyncio.wait_for(server.wait(), 5)
    print("Installed wheel: ordered inline media bytes, oversized and transfer-reference rejection")


async def process_info(marker):
    async def read_marker():
        while True:
            if marker.exists():
                fields = marker.read_text().splitlines()
                if len(fields) == 2 and fields[1].endswith("/module.sock"):
                    return int(fields[0]), pathlib.Path(fields[1])
            await asyncio.sleep(0.01)

    return await asyncio.wait_for(read_marker(), 5)


def assert_cleaned(info, runtime_root):
    pid, socket = info
    assert socket.parent.parent == runtime_root
    assert not list(runtime_root.iterdir()), list(runtime_root.iterdir())
    try:
        os.kill(pid, 0)
    except ProcessLookupError as error:
        assert error.errno == errno.ESRCH
    else:
        raise AssertionError(f"module process {pid} was not reaped")


async def local_process_smoke(fixture):
    os.environ["ROUTER_TEST_HOST_ONLY"] = "never copy this"
    os.environ["ROUTER_MODULE_SOCKET"] = "not-the-instance-socket"
    # Keep the root short enough for Linux sockaddr_un.
    with tempfile.TemporaryDirectory(prefix="rn-", dir="/tmp") as temp:
        base = pathlib.Path(temp).resolve()
        runtime = base / "run"
        runtime.mkdir(mode=0o700)
        started = base / "started"
        ready = base / "ready"
        env = {"ROUTER_TEST_STARTED_FILE": str(started), "ROUTER_TEST_READY_FILE": str(ready)}
        config = dict(
            module_id="module-a", executable=pathlib.Path(fixture).resolve(),
            runtime_root=runtime, capability_id="lookup", operation_id="lookup",
            operation_version="1.0", args=["--uds"], env=env,
        )

        try:
            await RouterInstance.create_local_process(
                **(config | {"operation_id": "unknown"}), timeout_seconds=5,
            )
        except RuntimeError as error:
            assert "does not match configured operation" in str(error), error
        else:
            raise AssertionError("wire Ready bypassed route admission")
        assert ready.read_text() == "sending Ready"
        assert_cleaned(await process_info(started), runtime)
        started.unlink()

        instance = await RouterInstance.create_from_config(
            LocalProcessConfig(**config, timeout_seconds=5)
        )
        try:
            assert instance.is_ready()
            info = await process_info(started)
            assert info[1].is_socket()
            assert stat.S_IMODE(info[1].parent.stat().st_mode) == 0o700
            assert os.environ["ROUTER_MODULE_SOCKET"] == "not-the-instance-socket"
            result = await terminal(await instance.invoke({"query": "hello"}))
            assert result["outcome"] == "succeeded", result
            assert result["result"] == {"ok": True, "echo": {"query": "hello"}}, result
        finally:
            await asyncio.wait_for(asyncio.gather(instance.close(), instance.close()), 5)
        assert not instance.is_ready()
        assert_cleaned(info, runtime)
        started.unlink()

        stalled = config | {"env": env | {"ROUTER_TEST_STALL_SOCKET": "1"}}
        for stop in ("close", "cancel", "timeout"):
            instance = RouterInstance.from_local_process(**stalled)
            task = asyncio.create_task(instance.connect(timeout_seconds=2 if stop == "timeout" else 30))
            try:
                info = await process_info(started)
                assert not instance.is_ready()
                if stop == "close":
                    await asyncio.wait_for(instance.close(), 5)
                if stop == "cancel":
                    task.cancel()
                try:
                    await asyncio.wait_for(task, 5)
                except asyncio.CancelledError:
                    assert stop == "cancel"
                except RuntimeError as error:
                    expected = {"close": "closed during connect", "timeout": "socket connection timed out"}
                    assert expected[stop] in str(error), error
                else:
                    raise AssertionError("stalled child became Ready")
                if stop != "cancel":
                    assert_cleaned(info, runtime)
            finally:
                await asyncio.wait_for(instance.close(), 5)
                await asyncio.gather(task, return_exceptions=True)
            assert_cleaned(info, runtime)
            started.unlink()

        try:
            await RouterInstance.create_local_process(**(config | {"executable": base / "missing"}))
        except RuntimeError as error:
            assert "launcher I/O failed" in str(error), error
        else:
            raise AssertionError("missing executable started")
        assert not list(runtime.iterdir())
    print("Installed wheel: Linux UDS call, isolated env, close, post-Ready and partial startup rollback")


async def wait_for_marker(path):
    async def wait():
        while not path.exists():
            await asyncio.sleep(0.01)

    await asyncio.wait_for(wait(), 5)


async def remote_tls_smoke(fixture):
    token = secrets.token_urlsafe(24)
    wrong_token = secrets.token_urlsafe(24)
    reference = "test/" + secrets.token_hex(12)

    async def rejected(awaitable, reason):
        try:
            await asyncio.wait_for(awaitable, 5)
        except RuntimeError as error:
            message = str(error)
            assert all(value not in message for value in (
                token, wrong_token, reference, "fixture-private-auth-detail",
            )), (
                "startup error exposed credential material or raw peer detail"
            )
            assert reason in message, "unexpected remote TLS startup error"
        else:
            raise AssertionError("remote TLS startup unexpectedly succeeded")

    for mode in ("serve", "stall"):
        with tempfile.TemporaryDirectory(prefix="rn-tls-") as tmp:
            cert = pathlib.Path(tmp) / "cert.pem"
            connect = cert.with_suffix(".connect")
            closed = cert.with_suffix(".closed")
            server = await asyncio.create_subprocess_exec(
                str(pathlib.Path(fixture).resolve()), "--tls", str(cert), str(connect), mode,
                env=os.environ | {"ROUTER_TEST_BEARER_TOKEN": token},
                stdout=asyncio.subprocess.PIPE,
            )
            try:
                port = int(await asyncio.wait_for(server.stdout.readline(), 5))
                config = dict(
                    module_id="module-a", endpoint=f"grpcs://localhost:{port}",
                    capability_id="lookup", operation_id="lookup", operation_version="1.0",
                    credential_ref=reference, bearer_token=token, ca_pem=cert.read_text(),
                )
                if mode == "stall":
                    for stop in ("timeout", "close", "cancel"):
                        instance = RouterInstance.from_remote_tls(**config)
                        startup = asyncio.create_task(instance.connect(2 if stop == "timeout" else 30))
                        try:
                            await wait_for_marker(connect)
                            assert not instance.is_ready()
                            if stop == "close":
                                await asyncio.wait_for(instance.close(), 5)
                                await rejected(startup, "closed during connect")
                            elif stop == "cancel":
                                startup.cancel()
                                try:
                                    await startup
                                except asyncio.CancelledError:
                                    pass
                                else:
                                    raise AssertionError("cancelled startup completed")
                            else:
                                await rejected(startup, "timed out before admission")
                        finally:
                            await asyncio.wait_for(instance.close(), 5)
                            await asyncio.gather(startup, return_exceptions=True)
                        assert not instance.is_ready()
                        await wait_for_marker(closed)
                        connect.unlink()
                        closed.unlink()
                    continue

                for changes in ({"ca_pem": None}, {"endpoint": f"https://127.0.0.1:{port}"}):
                    await rejected(RouterInstance.create_remote_tls(**(config | changes)), "TLS connection failed")
                    assert not connect.exists(), "credentials reached a peer without verified identity"

                for changes in ({"endpoint": f"http://127.0.0.1:{port}"}, {"bearer_token": token + "\n"}):
                    try:
                        RouterInstance.from_remote_tls(**(config | changes))
                    except ValueError as error:
                        assert token not in str(error) and reference not in str(error)
                    else:
                        raise AssertionError("invalid remote TLS configuration was accepted")

                await rejected(
                    RouterInstance.create_remote_tls(**(config | {"bearer_token": wrong_token})),
                    "remote authentication failed",
                )
                assert connect.read_bytes() == b"rejected Connect"
                await rejected(
                    RouterInstance.create_remote_tls(**(config | {"operation_id": "unknown"})),
                    "does not match configured operation",
                )
                await wait_for_marker(closed)
                assert connect.read_bytes() == b"authenticated Connect"
                closed.unlink()

                settings = dict(config)
                bearer_token = settings.pop("bearer_token")
                instance = await RouterInstance.create_from_config(
                    RemoteTlsConfig(**settings, timeout_seconds=5), bearer_token=bearer_token,
                )
                try:
                    assert instance.is_ready()
                    assert all(value not in repr(instance) for value in (token, reference))
                    result = await terminal(await instance.invoke({"query": "hello"}))
                    assert result["outcome"] == "succeeded", result
                    assert result["result"] == {"ok": True, "echo": {"query": "hello"}}, result
                finally:
                    await asyncio.wait_for(asyncio.gather(instance.close(), instance.close()), 5)
                assert not instance.is_ready()
                await wait_for_marker(closed)
            finally:
                if server.returncode is None:
                    server.kill()
                await asyncio.wait_for(server.wait(), 5)
    print("Installed wheel: verified remote TLS, Bearer, admission, unary terminal, rollback and close")


async def credential_rotation_smoke(fixture):
    old_token = secrets.token_urlsafe(24)
    replacement_token = secrets.token_urlsafe(24)
    reference = "test/" + secrets.token_hex(12)
    private_values = (old_token, replacement_token, reference, "fixture-private-auth-detail")

    def assert_redacted(value):
        assert all(secret not in json.dumps(value) for secret in private_values), (
            "credential material or raw peer detail escaped the API"
        )

    async def expect_peer(*expected):
        for event in expected:
            observed = (await asyncio.wait_for(server.stdout.readline(), 5)).decode().strip()
            assert observed == event, f"unexpected fixture milestone (expected {event})"

    async def expect_closed(call):
        assert await asyncio.wait_for(call.next_update(), 5) == {
            "type": "closed", "invocation_id": call.invocation_id,
        }

    async def close(router):
        await asyncio.wait_for(router.close(), 5)

    with tempfile.TemporaryDirectory(prefix="rn-rotation-") as tmp:
        cert = pathlib.Path(tmp) / "cert.pem"
        control = cert.with_suffix(".connect")
        server = await asyncio.create_subprocess_exec(
            str(pathlib.Path(fixture).resolve()), "--tls", str(cert), str(control), "rotation",
            env=os.environ | {
                "ROUTER_TEST_BEARER_TOKEN": old_token,
                "ROUTER_TEST_REPLACEMENT_TOKEN": replacement_token,
            },
            stdout=asyncio.subprocess.PIPE,
        )
        startup = None
        try:
            port = int(await asyncio.wait_for(server.stdout.readline(), 5))
            config = RemoteTlsConfig(
                module_id="module-a", endpoint=f"grpcs://localhost:{port}",
                capability_id="lookup", operation_id="lookup", operation_version="1.0",
                credential_ref=reference, ca_pem=cert.read_text(), timeout_seconds=15,
                diagnostics_capacity=64,
            )
            # Model the host's resolver separately from the module's operator signal.
            resolved = {reference: old_token}

            def instance(token):
                return RouterInstance.from_remote_tls(
                    module_id=config.module_id, endpoint=config.endpoint, capability_id=config.capability_id,
                    operation_id=config.operation_id, operation_version=config.operation_version,
                    credential_ref=config.credential_ref, ca_pem=config.ca_pem,
                    bearer_token=token, diagnostics_capacity=config.diagnostics_capacity,
                )

            async with AsyncExitStack() as cleanup:
                old = await RouterInstance.create_from_config(config, bearer_token=resolved[reference])
                cleanup.push_async_callback(close, old)
                await expect_peer("admitted old", "ready old")
                first = await asyncio.wait_for(old.invoke({"query": "hello"}), 5)
                await expect_peer(f"invocation old {first.invocation_id}")
                inflight = await asyncio.wait_for(old.invoke({"query": "hold-for-revocation"}), 5)
                await expect_peer(f"invocation old {inflight.invocation_id}")
                # On the same ordered stream, Accepted for call two proves that call
                # one's terminal reached the Router. Leave that terminal unread.
                assert await asyncio.wait_for(inflight.next_update(), 5) == {
                    "type": "accepted", "invocation_id": inflight.invocation_id,
                }

                resolved[reference] = replacement_token
                replacement = instance(resolved[reference])
                cleanup.push_async_callback(close, replacement)
                startup = asyncio.create_task(replacement.connect(config.timeout_seconds))
                await expect_peer("admitted replacement", "waiting replacement Ready")
                assert not startup.done() and not replacement.is_ready()
                await expect_error(replacement.invoke({"query": "hello"}), RuntimeError, "not ready")

                # The host stops assigning old work here. Independently, the fixture
                # revokes the old stream while replacement Ready is still withheld.
                control.with_suffix(".revoke-old").touch()
                await expect_peer("revoked old", "closed old")
                lost = await terminal(inflight)
                assert (lost["outcome"], lost["cause"], lost["execution"]) == (
                    "unknown", "transportlost", "possiblystarted",
                ), lost
                assert not lost["retry_hint"] and lost["result"] is None
                preserved = await terminal(first)
                assert (preserved["outcome"], preserved["cause"], preserved["execution"]) == (
                    "succeeded", None, "completed",
                ), preserved
                assert preserved["result"] == {"ok": True, "echo": {"query": "hello"}}
                await expect_closed(first)
                await expect_closed(inflight)
                assert not startup.done() and not replacement.is_ready()
                await close(old)

                rejected = instance(old_token)
                cleanup.push_async_callback(close, rejected)
                try:
                    await asyncio.wait_for(rejected.connect(5), 6)
                except RuntimeError as error:
                    assert_redacted(str(error))
                    assert "remote authentication failed" in str(error)
                else:
                    raise AssertionError("revoked credential reached Ready")
                assert not rejected.is_ready()
                await expect_peer("rejected old")

                control.with_suffix(".replacement-ready").touch()
                await asyncio.wait_for(startup, 5)
                await expect_peer("ready replacement")
                assert replacement.is_ready()
                fresh = await asyncio.wait_for(replacement.invoke({"query": "hello"}), 5)
                assert fresh.invocation_id not in (first.invocation_id, inflight.invocation_id)
                await expect_peer(f"invocation replacement {fresh.invocation_id}")
                fresh_terminal = await terminal(fresh)
                assert fresh_terminal["outcome"] == "succeeded", fresh_terminal
                assert fresh_terminal["result"] == preserved["result"]
                await expect_closed(fresh)
                await close(replacement)
                # An unexpected invocation or reconnect would appear before close.
                await expect_peer("closed replacement")
                for router in (old, rejected, replacement):
                    snapshot = router.drain_diagnostics()
                    assert snapshot is not None
                    if router in (old, replacement):
                        assert any(event["kind"] == "generation_ready" for event in snapshot["events"])
                    assert_redacted(snapshot)
                for update in (lost, preserved, fresh_terminal):
                    assert_redacted(update)
        finally:
            try:
                if startup is not None:
                    await asyncio.wait_for(asyncio.gather(startup, return_exceptions=True), 5)
            finally:
                if server.returncode is None:
                    server.kill()
                await asyncio.wait_for(server.wait(), 5)
    print("Installed wheel: TLS credential rotation, revocation, terminal preservation and no replay")


async def smoke(fixture):
    await main(fixture)
    await handshake_close_smoke(fixture)
    await events_smoke(fixture)
    await advertised_media_smoke(fixture)
    await remote_tls_smoke(fixture)
    await credential_rotation_smoke(fixture)
    if sys.platform == "linux":
        await local_process_smoke(fixture)


if __name__ == "__main__":
    asyncio.run(smoke(sys.argv[1] if len(sys.argv) > 1 else "target/release/examples/scripted_module"))
