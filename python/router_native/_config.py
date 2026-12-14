"""Host-provided settings for the supported native startup profiles."""

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from os import PathLike
from types import MappingProxyType


@dataclass(frozen=True, kw_only=True)
class EndpointConfig:
    """A single numeric loopback HTTP or Linux UDS endpoint."""

    module_id: str
    endpoint: str
    capability_id: str
    operation_id: str
    operation_version: str
    timeout_seconds: float | None = None
    diagnostics_capacity: int | None = None
    enable_items: bool = False


@dataclass(frozen=True, kw_only=True)
class LocalProcessConfig:
    """A Linux child with host-supplied absolute executable and runtime paths."""

    module_id: str
    executable: str | PathLike[str]
    runtime_root: str | PathLike[str]
    capability_id: str
    operation_id: str
    operation_version: str
    args: Sequence[str] = field(default=(), repr=False)
    env: Mapping[str, str] | None = field(default=None, repr=False)
    timeout_seconds: float | None = None
    diagnostics_capacity: int | None = None
    enable_items: bool = False

    def __post_init__(self) -> None:
        object.__setattr__(self, "args", tuple(self.args))
        if self.env is not None:
            object.__setattr__(self, "env", MappingProxyType(dict(self.env)))


@dataclass(frozen=True, kw_only=True)
class RemoteTlsConfig:
    """One remote TLS operation; the host supplies the resolved token separately."""

    module_id: str
    endpoint: str
    capability_id: str
    operation_id: str
    operation_version: str
    credential_ref: str
    ca_pem: str | None = field(default=None, repr=False)
    timeout_seconds: float | None = None
    diagnostics_capacity: int | None = None
    enable_items: bool = False
    enable_transfer_results: bool = False


@dataclass(frozen=True, kw_only=True)
class RemoteModuleConfig:
    """A required TLS module with one allowed unary operation."""

    module_id: str
    endpoint: str
    capability_id: str
    operation_id: str
    credential_ref: str
    ca_pem: str | None = field(default=None, repr=False)


@dataclass(frozen=True, kw_only=True)
class RoutedRouterConfig:
    """One unary route and its shared startup timeout and diagnostics capacity."""

    source: RemoteModuleConfig
    target: RemoteModuleConfig
    route_id: str
    timeout_seconds: float | None = None
    diagnostics_capacity: int | None = None


@dataclass(frozen=True, kw_only=True)
class HostEntrypointConfig:
    """The exact operation that host invocations will target."""

    module_id: str
    capability_id: str
    operation_id: str
    operation_version: str


@dataclass(frozen=True, kw_only=True)
class RouteConfig:
    """An explicitly permitted route from one module operation to another."""

    route_id: str
    source_module: str
    source_operation: str
    target_module: str
    target_capability: str
    target_operation: str


@dataclass(frozen=True, kw_only=True)
class RoutedTlsConfig:
    """Required TLS modules, permitted routes, and one host entrypoint."""

    modules: Sequence[RemoteModuleConfig]
    routes: Sequence[RouteConfig]
    host: HostEntrypointConfig
    timeout_seconds: float | None = None
    diagnostics_capacity: int | None = None

    def __post_init__(self) -> None:
        object.__setattr__(self, "modules", tuple(self.modules))
        object.__setattr__(self, "routes", tuple(self.routes))
