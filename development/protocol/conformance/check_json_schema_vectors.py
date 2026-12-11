#!/usr/bin/env python3
"""Run router-json-schema-1 golden vectors with Python jsonschema.

Requires the `jsonschema` package (Draft 2020-12 support). This is one
implementation's result; cross-language agreement is checked by running the
same JSON file in independent implementations.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import Any

from jsonschema import Draft202012Validator

ROOT = Path(__file__).resolve().parent
VECTORS = ROOT / "router-json-schema-1-vectors.json"

SUPPORTED = {
    "$defs", "$ref", "type", "title", "description", "enum", "const",
    "properties", "required", "additionalProperties", "minProperties",
    "maxProperties", "items", "minItems", "maxItems", "uniqueItems",
    "minLength", "maxLength", "minimum", "maximum", "exclusiveMinimum",
    "exclusiveMaximum",
}
TYPES = {"object", "array", "string", "integer", "number", "boolean", "null"}
ANNOTATIONS = {"title", "description"}


def profile_schema_valid(schema: Any, root: Any | None = None, seen: set[int] | None = None) -> bool:
    """Check the normative bounded keyword/type/ref rules for these fixtures."""
    if root is None:
        root = schema
    if seen is None:
        seen = set()
    if not isinstance(schema, dict) or id(schema) in seen:
        return False
    seen.add(id(schema))
    if set(schema) - SUPPORTED:
        return False
    defs = schema.get("$defs", {})
    if not isinstance(defs, dict):
        return False
    if "$ref" in schema:
        if set(schema) - ({"$ref", "$defs"} | ANNOTATIONS):
            return False
        ref = schema["$ref"]
        if not isinstance(ref, str) or not (ref == "#" or ref.startswith("#/")):
            return False
        for definition in defs.values():
            if not profile_schema_valid(definition, root, seen.copy()):
                return False
        target: Any = root
        if ref != "#":
            for raw in ref[2:].split("/"):
                token = raw.replace("~1", "/").replace("~0", "~")
                if not isinstance(target, dict) or token not in target:
                    return False
                target = target[token]
        if not isinstance(target, dict) or id(target) in seen:
            return False
        return profile_schema_valid(target, root, seen.copy())
    for definition in defs.values():
        if not profile_schema_valid(definition, root, seen.copy()):
            return False
    typ = schema.get("type")
    if typ not in TYPES:
        return False
    if typ == "object":
        if "additionalProperties" not in schema:
            return False
        props = schema.get("properties", {})
        if not isinstance(props, dict):
            return False
        required = schema.get("required", [])
        if not isinstance(required, list) or any(not isinstance(k, str) or k not in props for k in required):
            return False
        for child in props.values():
            if not profile_schema_valid(child, root, seen.copy()):
                return False
        ap = schema["additionalProperties"]
        if isinstance(ap, dict) and not profile_schema_valid(ap, root, seen.copy()):
            return False
        if not isinstance(ap, (bool, dict)):
            return False
    elif typ == "array":
        if "items" not in schema or not profile_schema_valid(schema["items"], root, seen.copy()):
            return False
    elif any(k in schema for k in {"properties", "required", "additionalProperties", "items"}):
        return False
    return True


def main() -> int:
    cases = json.loads(VECTORS.read_text(encoding="utf-8"))
    failures: list[str] = []
    checks = 0
    for vector in cases["vectors"]:
        schema = vector["schema"]
        expected_schema_valid = vector.get("schemaValid", True)
        actual_schema_valid = profile_schema_valid(schema)
        checks += 1
        if actual_schema_valid != expected_schema_valid:
            failures.append(f"{vector['id']}: schema validity expected {expected_schema_valid}, got {actual_schema_valid}")
            continue
        if not actual_schema_valid:
            continue
        try:
            Draft202012Validator.check_schema(schema)
            validator = Draft202012Validator(schema)
        except Exception as exc:  # noqa: BLE001 - report fixture failure, not traceback
            failures.append(f"{vector['id']}: Draft 2020-12 schema rejected: {exc}")
            continue
        for case in vector.get("instances", []):
            actual = validator.is_valid(case["value"])
            checks += 1
            if actual != case["valid"]:
                failures.append(
                    f"{vector['id']}: instance {case['value']!r}: expected {case['valid']}, got {actual}"
                )
    if failures:
        print("FAIL")
        print("\n".join(f"- {failure}" for failure in failures))
        return 1
    print(f"PASS: {len(cases['vectors'])} schema vectors; {checks} schema/instance checks")
    print("Validator: Python jsonschema Draft202012Validator (single implementation; not cross-language proof)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
