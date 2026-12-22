import asyncio
import sys

import pytest

from router_native import CallHandle, RouterInstance, native_status


def test_call_handle_async_iteration_stops_at_closed_update():
    class NativeHandle:
        invocation_id = "call-1"

        def __init__(self):
            self.updates = iter([
                '{"type":"progress","invocation_id":"call-1"}',
                '{"type":"terminal","invocation_id":"call-1"}',
                '{"type":"closed","invocation_id":"call-1"}',
            ])

        async def next_update(self):
            return next(self.updates)

        async def cancel(self):
            pass

    async def collect():
        call = CallHandle(NativeHandle())
        return call.invocation_id, [update async for update in call]

    invocation_id, updates = asyncio.run(collect())
    assert invocation_id == "call-1"
    assert [update["type"] for update in updates] == ["progress", "terminal"]


def test_native_extension_imports():
    assert native_status() == "native Router binding loaded"
    assert RouterInstance is not None
    assert CallHandle is not None


def test_instance_config_validated_before_connect():
    with pytest.raises(ValueError):
        RouterInstance.from_endpoint("", "http://127.0.0.1:50051", "lookup", "lookup", "1.0")


def test_invalid_endpoint_scheme_is_rejected():
    with pytest.raises(ValueError):
        RouterInstance.from_endpoint("module-a", "file:///tmp/module.sock", "lookup", "lookup", "1.0")


def test_instance_closes_idempotently():
    async def close_twice():
        instance = RouterInstance.from_endpoint(
            "module-a", "http://127.0.0.1:50051", "lookup", "lookup", "1.0"
        )
        await instance.close()
        await instance.close()
        assert not instance.is_ready()

    asyncio.run(close_twice())


def test_routed_router_context_manager_closes_on_startup_failure():
    from router_native import RemoteModule, RoutedRouter

    async def close_on_failure():
        source = RemoteModule(
            "source", "https://source.example:1", "lookup", "lookup",
            credential_ref="source-token", bearer_token="not-logged",
        )
        target = RemoteModule(
            "target", "https://target.example:2", "lookup", "lookup",
            credential_ref="target-token", bearer_token="not-logged",
        )
        router = RoutedRouter(source, target, "route")
        with pytest.raises(RuntimeError):
            async with router:
                pytest.fail("unavailable peers must fail before entering the context")
        # Close remains safe after the __aenter__ cleanup path.
        await router.close()

    asyncio.run(close_on_failure())


def test_invoke_requires_ready_instance():
    async def invoke_before_connect():
        instance = RouterInstance.from_endpoint(
            "module-a", "http://127.0.0.1:50051", "lookup", "lookup", "1.0"
        )
        with pytest.raises(RuntimeError, match="not ready"):
            await instance.invoke("{}")
        await instance.close()

    asyncio.run(invoke_before_connect())


def test_invalid_payload_is_rejected_before_connection():
    instance = RouterInstance.from_endpoint(
        "module-a", "http://127.0.0.1:50051", "lookup", "lookup", "1.0"
    )
    with pytest.raises(ValueError, match="valid JSON"):
        instance.invoke("{")
    with pytest.raises(ValueError, match="JSON object"):
        instance.invoke("[]")
    with pytest.raises(ValueError, match="output_mode"):
        instance.invoke("{}", "invalid")
    with pytest.raises(ValueError, match="output_mode='items'"):
        instance.invoke("{}", "items")


def test_unavailable_module_fails_connection_and_stays_closeable():
    async def connect_to_closed_port():
        instance = RouterInstance.from_endpoint(
            "module-a", "http://127.0.0.1:1", "lookup", "lookup", "1.0"
        )
        with pytest.raises(RuntimeError, match="connection (failed|timed out)"):
            await instance.connect(timeout_seconds=1)
        assert not instance.is_ready()
        await instance.close()

    asyncio.run(connect_to_closed_port())


def test_closed_instance_rejects_future_operations():
    async def operate_after_close():
        instance = RouterInstance.from_endpoint(
            "module-a", "http://127.0.0.1:50051", "lookup", "lookup", "1.0"
        )
        await instance.close()
        with pytest.raises(RuntimeError, match="closed"):
            await instance.connect(timeout_seconds=1)
        with pytest.raises(RuntimeError, match="closed"):
            await instance.invoke("{}")

    asyncio.run(operate_after_close())


@pytest.mark.parametrize("endpoint", [
    "http://localhost:50051", "http://192.0.2.1:50051",
    "http://127.0.0.1", "http://127.0.0.1:0", "http://127.0.0.1:50051/path",
])
def test_rejects_endpoints_outside_numeric_loopback_profile(endpoint):
    with pytest.raises(ValueError):
        RouterInstance.from_endpoint("module-a", endpoint, "lookup", "lookup", "1.0")


def test_close_interrupts_tcp_startup():
    # This peer stalls before the wire Handshake; the installed-wheel scripted
    # smoke covers close after the fixture has received the Handshake.
    async def run():
        connected = asyncio.Event()
        disconnected = asyncio.Event()

        async def stall(reader, writer):
            connected.set()
            try:
                await reader.read()
            finally:
                writer.close()
                await writer.wait_closed()
            disconnected.set()

        async with await asyncio.start_server(stall, "127.0.0.1", 0) as server:
            port = server.sockets[0].getsockname()[1]
            instance = RouterInstance.from_endpoint(
                "module-a", f"http://127.0.0.1:{port}", "lookup", "lookup", "1.0"
            )
            task = asyncio.create_task(instance.connect(timeout_seconds=30))
            try:
                await asyncio.wait_for(connected.wait(), 3)
                await asyncio.wait_for(instance.close(), 3)
                with pytest.raises(RuntimeError, match="closed during connect"):
                    await asyncio.wait_for(task, 3)
                await asyncio.wait_for(disconnected.wait(), 3)
                assert not instance.is_ready()
            finally:
                await asyncio.wait_for(instance.close(), 3)
                await asyncio.wait_for(asyncio.gather(task, return_exceptions=True), 3)

    asyncio.run(run())


@pytest.mark.skipif(sys.platform == "linux", reason="non-Linux platform boundary")
def test_local_process_profile_is_unsupported(tmp_path):
    with pytest.raises(RuntimeError, match="only on Linux"):
        RouterInstance.from_local_process(
            module_id="module-a", executable=tmp_path / "fixture", runtime_root=tmp_path,
            capability_id="lookup", operation_id="lookup", operation_version="1.0",
        )


@pytest.mark.skipif(sys.platform != "linux", reason="Linux local process profile")
def test_local_process_rejects_reserved_socket_env(tmp_path):
    with pytest.raises(ValueError, match="reserved module environment"):
        RouterInstance.from_local_process(
            module_id="module-a", executable=tmp_path / "fixture", runtime_root=tmp_path,
            capability_id="lookup", operation_id="lookup", operation_version="1.0",
            env={"ROUTER_MODULE_SOCKET": "/tmp/not-the-instance.sock"},
        )
