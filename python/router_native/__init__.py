"""Async Python facade for the in-process Router native extension."""

import base64
import json
from collections.abc import Coroutine, Mapping, Sequence
from dataclasses import dataclass
from os import PathLike
from typing import Any, overload

from ._config import (
    EndpointConfig,
    HostEntrypointConfig,
    LocalProcessConfig,
    RemoteModuleConfig,
    RemoteTlsConfig,
    RouteConfig,
    RoutedRouterConfig,
    RoutedTlsConfig,
)
from ._router_native import CallHandle as _CallHandle
from ._router_native import RemoteModule as _RemoteModule
from ._router_native import RootHandle as RootHandle
from ._router_native import RoutedRouter as _RoutedRouter
from ._router_native import RouterInstance as _RouterInstance, native_status


def _diagnostics_options(capacity: int | None) -> dict[str, int]:
    # Keep the default call signature for subclasses overriding a factory or constructor.
    return {} if capacity is None else {"diagnostics_capacity": capacity}


def _json_object(payload: dict[str, Any] | str) -> str:
    if isinstance(payload, dict):
        return json.dumps(payload, separators=(",", ":"), ensure_ascii=False)
    if isinstance(payload, str):
        try:
            decoded = json.loads(payload)
        except json.JSONDecodeError as error:
            raise ValueError("payload must contain valid JSON") from error
        if not isinstance(decoded, dict):
            raise ValueError("payload must be a JSON object")
        return payload
    raise TypeError("payload must be a dict or JSON string")


@dataclass(frozen=True, kw_only=True)
class ExpectedTransferResult:
    """Trusted host metadata for one module-to-Router result."""

    length: int
    sha256: bytes
    media_type: str

    def __post_init__(self) -> None:
        if type(self.length) is not int or not 0 < self.length < 2**64:
            raise ValueError("length must be a positive unsigned 64-bit integer")
        if not isinstance(self.sha256, bytes) or len(self.sha256) != 32:
            raise ValueError("sha256 must contain exactly 32 digest bytes")
        if not isinstance(self.media_type, str):
            raise TypeError("media_type must be a string")


class CallHandle:
    """One invocation and its ordered bounded update stream."""

    def __init__(self, handle: _CallHandle) -> None:
        self._native = handle

    @property
    def invocation_id(self) -> str:
        return self._native.invocation_id

    async def cancel(self) -> None:
        await self._native.cancel()

    async def read_transfer_result(self, transfer_id: str, *, offset: int, max_bytes: int) -> bytes:
        """Copy at most one chunk of a reference delivered by this handle."""
        return await self._native.read_transfer_result(transfer_id, offset, max_bytes)

    async def next_update(self) -> dict[str, Any]:
        """Receive a correlated update, discriminated by its ``type`` field."""
        update = json.loads(await self._native.next_update())
        if update["type"] == "event" and "data" in update:
            for part in update["data"]:
                if "inline_data" in part:
                    part["inline_data"] = base64.b64decode(part["inline_data"])
                if part["digest"] is not None:
                    part["digest"]["value"] = base64.b64decode(part["digest"]["value"])
        return update

    def __aiter__(self) -> "CallHandle":
        """Iterate updates through the final ``closed`` marker."""
        return self

    async def __anext__(self) -> dict[str, Any]:
        update = await self.next_update()
        if update.get("type") == "closed":
            raise StopAsyncIteration
        return update


class RemoteModule:
    """TLS connection and operation configuration for one routed module."""

    def __init__(
        self, module_id: str, endpoint: str, capability_id: str, operation_id: str,
        *, credential_ref: str, bearer_token: str, ca_pem: str | None = None,
    ) -> None:
        self._native = _RemoteModule(
            module_id, endpoint, capability_id, operation_id,
            credential_ref=credential_ref, bearer_token=bearer_token, ca_pem=ca_pem,
        )


class RoutedRouter:
    """A unary host entrypoint with explicitly configured routes between TLS modules."""

    def __init__(
        self, source: RemoteModule, target: RemoteModule, route_id: str,
        *, diagnostics_capacity: int | None = None,
    ) -> None:
        if not isinstance(source, RemoteModule) or not isinstance(target, RemoteModule):
            raise TypeError("source and target must be RemoteModule instances")
        self._native = _RoutedRouter(
            source._native, target._native, route_id, diagnostics_capacity=diagnostics_capacity,
        )

    @classmethod
    async def create_from_config(
        cls, config: RoutedRouterConfig, *, source_bearer_token: str, target_bearer_token: str,
    ) -> "RoutedRouter":
        """Validate one route and admit both modules with host-resolved tokens."""
        if not isinstance(config, RoutedRouterConfig):
            raise TypeError("config must be a RoutedRouterConfig")
        if not isinstance(config.source, RemoteModuleConfig) or not isinstance(
            config.target, RemoteModuleConfig
        ):
            raise TypeError("source and target must be RemoteModuleConfig instances")

        def remote_module(module: RemoteModuleConfig, bearer_token: str) -> RemoteModule:
            return RemoteModule(
                module.module_id, module.endpoint, module.capability_id, module.operation_id,
                credential_ref=module.credential_ref, bearer_token=bearer_token,
                ca_pem=module.ca_pem,
            )

        return await cls.create(
            source=remote_module(config.source, source_bearer_token),
            target=remote_module(config.target, target_bearer_token), route_id=config.route_id,
            timeout_seconds=config.timeout_seconds, diagnostics_capacity=config.diagnostics_capacity,
        )

    @classmethod
    async def create_from_tls_config(
        cls, config: RoutedTlsConfig, *, bearer_tokens: Mapping[str, str],
    ) -> "RoutedRouter":
        """Start all required modules using host-resolved tokens keyed by credential reference."""
        if not isinstance(config, RoutedTlsConfig):
            raise TypeError("config must be a RoutedTlsConfig")
        if not isinstance(config.host, HostEntrypointConfig):
            raise TypeError("host must be a HostEntrypointConfig")
        if not all(isinstance(route, RouteConfig) for route in config.routes):
            raise TypeError("routes must contain RouteConfig instances")
        if not isinstance(bearer_tokens, Mapping):
            raise TypeError("bearer_tokens must be a mapping keyed by credential reference")
        modules = []
        for module in config.modules:
            if not isinstance(module, RemoteModuleConfig):
                raise TypeError("modules must contain RemoteModuleConfig instances")
            if not isinstance(module.credential_ref, str):
                raise TypeError("credential_ref must be a string")
            if module.credential_ref not in bearer_tokens:
                raise ValueError("missing bearer token for a configured TLS module")
            modules.append(_RemoteModule(
                module.module_id, module.endpoint, module.capability_id, module.operation_id,
                credential_ref=module.credential_ref,
                bearer_token=bearer_tokens[module.credential_ref], ca_pem=module.ca_pem,
            ))
        native = _RoutedRouter.from_configured(
            modules, config.routes, config.host, diagnostics_capacity=config.diagnostics_capacity,
        )
        router = cls.__new__(cls)
        router._native = native
        await router._connect_or_close(config.timeout_seconds)
        return router

    @classmethod
    async def create(
        cls, *, source: RemoteModule, target: RemoteModule, route_id: str,
        timeout_seconds: float | None = None,
        diagnostics_capacity: int | None = None,
    ) -> "RoutedRouter":
        """Connect both modules and return after startup admission."""
        router = cls(source, target, route_id, **_diagnostics_options(diagnostics_capacity))
        await router._connect_or_close(timeout_seconds)
        return router

    async def _connect_or_close(self, timeout_seconds: float | None) -> None:
        try:
            await self.connect(timeout_seconds)
        except BaseException:
            await self.close()
            raise

    async def connect(self, timeout_seconds: float | None = None) -> None:
        await self._native.connect(timeout_seconds)

    def invoke(self, payload: dict[str, Any] | str) -> Coroutine[Any, Any, CallHandle]:
        """Start a unary invocation on the host entrypoint and return its call handle."""
        return self._invoke(_json_object(payload))

    async def _invoke(self, input_json: str) -> CallHandle:
        return CallHandle(await self._native.invoke(input_json))

    def start_root(
        self, payload: dict[str, Any] | str, *, timeout_seconds: float | None = None,
    ) -> Coroutine[Any, Any, RootHandle]:
        """Start a root on the configured host entrypoint (at most five seconds)."""
        return self._start_root(_json_object(payload), timeout_seconds)

    async def _start_root(self, input_json: str, timeout_seconds: float | None) -> RootHandle:
        return await self._native.start_root(input_json, timeout_seconds=timeout_seconds)

    async def root_status(self, handle: RootHandle) -> dict[str, Any]:
        """Read this owner's state and retained outcome (or None) before close."""
        return json.loads(await self._native.root_status(handle))

    async def cancel_root(self, handle: RootHandle) -> None:
        """Revoke this root's route admission without waiting for remote termination."""
        await self._native.cancel_root(handle)

    async def close(self) -> None:
        await self._native.close()

    async def __aenter__(self) -> "RoutedRouter":
        """Connect on entry and guarantee the native owner is closed on exit."""
        try:
            await self.connect()
        except BaseException:
            await self.close()
            raise
        return self

    async def __aexit__(self, exc_type: Any, exc: Any, traceback: Any) -> None:
        await self.close()

    def drain_diagnostics(self) -> dict[str, Any] | None:
        """Drain safe Connect events for the module set and read cumulative losses."""
        snapshot = self._native.drain_diagnostics()
        return None if snapshot is None else json.loads(snapshot)


class RouterInstance:
    """One Router instance with a loopback, Linux UDS, or remote TLS profile."""

    def __init__(
        self,
        *,
        module_id: str,
        endpoint: str,
        capability_id: str,
        operation_id: str,
        operation_version: str,
        diagnostics_capacity: int | None = None,
        enable_items: bool = False,
    ) -> None:
        self._native = _RouterInstance.from_endpoint(
            module_id, endpoint, capability_id, operation_id, operation_version,
            diagnostics_capacity=diagnostics_capacity, enable_items=enable_items,
        )

    @classmethod
    @overload
    async def create_from_config(
        cls, config: EndpointConfig | LocalProcessConfig,
    ) -> "RouterInstance": ...

    @classmethod
    @overload
    async def create_from_config(
        cls, config: RemoteTlsConfig, *, bearer_token: str,
    ) -> "RouterInstance": ...

    @classmethod
    async def create_from_config(
        cls, config: EndpointConfig | LocalProcessConfig | RemoteTlsConfig,
        *, bearer_token: str | None = None,
    ) -> "RouterInstance":
        """Validate and start the selected profile; only remote TLS takes a token."""
        if isinstance(config, RemoteTlsConfig):
            if bearer_token is None:
                raise TypeError("bearer_token is required for RemoteTlsConfig")
            return await cls.create_remote_tls(
                module_id=config.module_id, endpoint=config.endpoint,
                capability_id=config.capability_id, operation_id=config.operation_id,
                operation_version=config.operation_version, credential_ref=config.credential_ref,
                bearer_token=bearer_token, ca_pem=config.ca_pem,
                timeout_seconds=config.timeout_seconds, diagnostics_capacity=config.diagnostics_capacity,
                enable_items=config.enable_items,
                **({"enable_transfer_results": True} if config.enable_transfer_results else {}),
            )
        if bearer_token is not None:
            raise TypeError("bearer_token is only supported for RemoteTlsConfig")
        if isinstance(config, LocalProcessConfig):
            return await cls.create_local_process(
                module_id=config.module_id, executable=config.executable,
                runtime_root=config.runtime_root, capability_id=config.capability_id,
                operation_id=config.operation_id, operation_version=config.operation_version,
                args=config.args, env=config.env, timeout_seconds=config.timeout_seconds,
                diagnostics_capacity=config.diagnostics_capacity,
                enable_items=config.enable_items,
            )
        if isinstance(config, EndpointConfig):
            return await cls.create(
                module_id=config.module_id, endpoint=config.endpoint,
                capability_id=config.capability_id, operation_id=config.operation_id,
                operation_version=config.operation_version, timeout_seconds=config.timeout_seconds,
                diagnostics_capacity=config.diagnostics_capacity,
                enable_items=config.enable_items,
            )
        raise TypeError("config must be an EndpointConfig, LocalProcessConfig, or RemoteTlsConfig")

    @classmethod
    def from_endpoint(
        cls,
        module_id: str,
        endpoint: str,
        capability_id: str,
        operation_id: str,
        operation_version: str,
        *, diagnostics_capacity: int | None = None, enable_items: bool = False,
    ) -> "RouterInstance":
        return cls(
            module_id=module_id,
            endpoint=endpoint,
            capability_id=capability_id,
            operation_id=operation_id,
            operation_version=operation_version,
            enable_items=enable_items,
            **_diagnostics_options(diagnostics_capacity),
        )

    async def connect(self, timeout_seconds: float | None = None) -> None:
        await self._native.connect(timeout_seconds)

    @classmethod
    def from_remote_tls(
        cls, *, module_id: str, endpoint: str, capability_id: str, operation_id: str,
        operation_version: str, credential_ref: str, bearer_token: str,
        ca_pem: str | None = None, diagnostics_capacity: int | None = None,
        enable_items: bool = False,
        enable_transfer_results: bool = False,
    ) -> "RouterInstance":
        """Configure remote TLS without I/O; supply a host-resolved Bearer token."""
        native = _RouterInstance.from_remote_tls(
            module_id, endpoint, capability_id, operation_id, operation_version,
            credential_ref=credential_ref, bearer_token=bearer_token, ca_pem=ca_pem,
            diagnostics_capacity=diagnostics_capacity, enable_items=enable_items,
            enable_transfer_results=enable_transfer_results,
        )
        instance = cls.__new__(cls)
        instance._native = native
        return instance

    @classmethod
    async def create_remote_tls(
        cls, *, module_id: str, endpoint: str, capability_id: str, operation_id: str,
        operation_version: str, credential_ref: str, bearer_token: str,
        ca_pem: str | None = None, timeout_seconds: float | None = None,
        diagnostics_capacity: int | None = None,
        enable_items: bool = False,
        enable_transfer_results: bool = False,
    ) -> "RouterInstance":
        """Connect over verified TLS and return only after startup admission."""
        instance = cls.from_remote_tls(
            module_id=module_id, endpoint=endpoint, capability_id=capability_id,
            operation_id=operation_id, operation_version=operation_version,
            credential_ref=credential_ref, bearer_token=bearer_token, ca_pem=ca_pem,
            enable_items=enable_items,
            **({"enable_transfer_results": True} if enable_transfer_results else {}),
            **_diagnostics_options(diagnostics_capacity),
        )
        return await instance._connect_or_close(timeout_seconds)

    @classmethod
    def from_local_process(
        cls, *, module_id: str, executable: str | PathLike[str],
        runtime_root: str | PathLike[str], capability_id: str, operation_id: str,
        operation_version: str, args: Sequence[str] = (), env: Mapping[str, str] | None = None,
        diagnostics_capacity: int | None = None,
        enable_items: bool = False,
    ) -> "RouterInstance":
        """Configure a Linux child without starting it. The host supplies absolute paths."""
        native = _RouterInstance.from_local_process(
            module_id, executable, runtime_root, capability_id, operation_id, operation_version,
            args=list(args), env=dict(env) if env is not None else None,
            diagnostics_capacity=diagnostics_capacity, enable_items=enable_items,
        )
        instance = cls.__new__(cls)
        instance._native = native
        return instance

    @classmethod
    async def create_local_process(
        cls, *, module_id: str, executable: str | PathLike[str],
        runtime_root: str | PathLike[str], capability_id: str, operation_id: str,
        operation_version: str, args: Sequence[str] = (), env: Mapping[str, str] | None = None,
        timeout_seconds: float | None = None,
        diagnostics_capacity: int | None = None,
        enable_items: bool = False,
    ) -> "RouterInstance":
        instance = cls.from_local_process(
            module_id=module_id, executable=executable, runtime_root=runtime_root,
            capability_id=capability_id, operation_id=operation_id,
            operation_version=operation_version, args=args, env=env,
            enable_items=enable_items,
            **_diagnostics_options(diagnostics_capacity),
        )
        return await instance._connect_or_close(timeout_seconds)

    @classmethod
    async def create(
        cls, *, module_id: str, endpoint: str, capability_id: str,
        operation_id: str, operation_version: str, timeout_seconds: float | None = None,
        diagnostics_capacity: int | None = None,
        enable_items: bool = False,
    ) -> "RouterInstance":
        instance = cls(
            module_id=module_id, endpoint=endpoint, capability_id=capability_id,
            operation_id=operation_id, operation_version=operation_version,
            enable_items=enable_items,
            **_diagnostics_options(diagnostics_capacity),
        )
        return await instance._connect_or_close(timeout_seconds)

    async def _connect_or_close(self, timeout_seconds: float | None) -> "RouterInstance":
        try:
            await self.connect(timeout_seconds)
        except BaseException:
            await self.close()
            raise
        return self

    def is_ready(self) -> bool:
        return self._native.is_ready()

    def invoke(
        self, payload: dict[str, Any] | str, output_mode: str = "unary", *,
        expected_transfer_result: ExpectedTransferResult | None = None,
    ) -> Coroutine[Any, Any, CallHandle]:
        if output_mode not in ("unary", "events", "items"):
            raise ValueError("output_mode must be 'unary', 'events', or 'items'")
        if output_mode == "items" and not self._native.items_enabled:
            raise ValueError("output_mode='items' requires enable_items=True at startup")
        payload_json = _json_object(payload)
        if expected_transfer_result is None:
            return self._invoke(payload_json, output_mode)
        if not isinstance(expected_transfer_result, ExpectedTransferResult):
            raise TypeError("expected_transfer_result must be an ExpectedTransferResult")
        if output_mode != "events":
            raise ValueError("Transfer results require output_mode='events'")
        expected = expected_transfer_result
        return self._invoke(payload_json, output_mode, (expected.length, expected.sha256, expected.media_type))

    async def _invoke(
        self, payload_json: str, output_mode: str,
        expected: tuple[int, bytes, str] | None = None,
    ) -> CallHandle:
        args = () if expected is None else (expected,)
        handle = await self._native.invoke(payload_json, output_mode, *args)
        return CallHandle(handle)

    async def close(self) -> None:
        await self._native.close()

    def drain_diagnostics(self) -> dict[str, Any] | None:
        """Drain safe Connect events and read cumulative losses."""
        snapshot = self._native.drain_diagnostics()
        return None if snapshot is None else json.loads(snapshot)

    def __repr__(self) -> str:
        return repr(self._native)

    async def __aenter__(self) -> "RouterInstance":
        await self.connect()
        return self

    async def __aexit__(self, exc_type: Any, exc: Any, traceback: Any) -> None:
        await self.close()


__all__ = [
    "CallHandle", "EndpointConfig", "ExpectedTransferResult", "HostEntrypointConfig", "LocalProcessConfig", "RemoteModule",
    "RemoteModuleConfig", "RemoteTlsConfig", "RootHandle", "RouteConfig", "RoutedRouter", "RoutedRouterConfig",
    "RoutedTlsConfig", "RouterInstance", "native_status",
]
