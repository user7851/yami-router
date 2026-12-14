import asyncio
import sys
from dataclasses import replace

import pytest

from router_native import (
    EndpointConfig,
    LocalProcessConfig,
    RemoteModuleConfig,
    RemoteTlsConfig,
    RoutedRouter,
    RoutedRouterConfig,
    RouterInstance,
)


@pytest.fixture(autouse=True)
def assert_no_connect(monkeypatch):
    async def unexpected_connect(*args, **kwargs):
        pytest.fail("invalid settings reached Connect")

    monkeypatch.setattr(RouterInstance, "connect", unexpected_connect)
    monkeypatch.setattr(RoutedRouter, "connect", unexpected_connect)


@pytest.mark.parametrize(("overrides", "message"), [
    ({"endpoint": "file:///tmp/module.sock"}, "endpoint"),
    ({"diagnostics_capacity": 0}, "diagnostic buffer capacity"),
])
def test_endpoint_validation(overrides, message):
    config = EndpointConfig(
        module_id="module-a", endpoint="http://127.0.0.1:50051", capability_id="lookup",
        operation_id="lookup", operation_version="1.0",
    )
    with pytest.raises(ValueError, match=message):
        asyncio.run(RouterInstance.create_from_config(replace(config, **overrides)))


def test_invalid_remote_credential_is_rejected_without_disclosing_value():
    config = RemoteTlsConfig(
        module_id="module-a", endpoint="grpcs://module.example", capability_id="lookup",
        operation_id="lookup", operation_version="1.0", credential_ref="test/lookup/connect",
    )
    with pytest.raises(TypeError, match="bearer_token is required"):
        asyncio.run(RouterInstance.create_from_config(config))
    token = "test-secret"
    with pytest.raises(ValueError) as exc:
        asyncio.run(RouterInstance.create_from_config(config, bearer_token=token + "\n"))
    assert token not in str(exc.value)
    assert config.credential_ref not in str(exc.value)


def test_routed_config_validation():
    source = RemoteModuleConfig(
        module_id="module-a", endpoint="grpcs://source.example", capability_id="lookup",
        operation_id="lookup", credential_ref="test/source/connect",
    )
    config = RoutedRouterConfig(
        source=source, target=replace(source, endpoint="grpcs://target.example"), route_id="route",
    )
    with pytest.raises(ValueError, match="distinct module IDs"):
        asyncio.run(RoutedRouter.create_from_config(
            config, source_bearer_token="test-source", target_bearer_token="test-target",
        ))


def test_local_process_validation(tmp_path):
    config = LocalProcessConfig(
        module_id="module-a", executable=tmp_path / "fixture", runtime_root=tmp_path,
        capability_id="lookup", operation_id="lookup", operation_version="1.0",
        env={"ROUTER_MODULE_SOCKET": "/tmp/not-the-instance.sock"},
    )
    if sys.platform == "linux":
        expected = pytest.raises(ValueError, match="reserved module environment")
    else:
        expected = pytest.raises(RuntimeError, match="only on Linux")
    with expected:
        asyncio.run(RouterInstance.create_from_config(config))
