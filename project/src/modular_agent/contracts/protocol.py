from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Literal


@dataclass
class Request:
    content: str
    profile: str | None = None
    session_id: str | None = None
    system: str | None = None
    metadata: dict[str, Any] = field(default_factory=dict)
    max_steps: int | None = None
    request_id: str | None = None


@dataclass
class Block:
    type: str
    content: Any
    metadata: dict[str, Any] = field(default_factory=dict)


@dataclass
class ContextBlock:
    source: str
    content: Any
    metadata: dict[str, Any] = field(default_factory=dict)
    target: str = "next_model_call"


@dataclass
class ModuleEvent:
    module: str
    event: str
    payload: dict[str, Any] = field(default_factory=dict)


@dataclass
class Event:
    event: Literal["block", "status", "finished"]
    block: Block | None = None
    status: str | None = None
    metadata: dict[str, Any] = field(default_factory=dict)
    destination: str = "caller"


@dataclass
class ToolSpec:
    name: str
    description: str
    parameters: dict[str, Any]


@dataclass
class ToolCall:
    id: str
    name: str
    arguments: dict[str, Any]


@dataclass
class ModelResult:
    content: str | None
    tool_calls: list[ToolCall]
    assistant_message: dict[str, Any]
    model: str
    input_tokens: int | None = None
    output_tokens: int | None = None
    total_tokens: int | None = None
