#!/usr/bin/env python3
"""Run router-json-schema-1 vectors with Python's JSON Schema validator.

This is one implementation's result; cross-language agreement is checked by
running the same fixtures in independent implementations.
"""

from __future__ import annotations

import json
import math
import re
import sys
from pathlib import Path
from typing import Any

from jsonschema import Draft202012Validator

ROOT = Path(__file__).resolve().parent
VECTORS = ROOT / "router-json-schema-1-vectors.json"
NUMERIC_VECTORS = ROOT / "router-json-schema-1-numeric-vectors.json"
EXPONENT = re.compile(r"[eE]([+-]?\d+)$")
MAX_EXPONENT_MAGNITUDE = 10_000
SAFE_INTEGER = (1 << 53) - 1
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


def numeric_token_value(token: str) -> tuple[bool, float | None, str | None]:
    """Apply the profile's lexical and binary64 admission rules to one number token."""
    match = EXPONENT.search(token)
    if match and abs(int(match.group(1))) > MAX_EXPONENT_MAGNITUDE:
        return False, None, "exponent_limit"
    try:
        value = float(token)
    except (OverflowError, ValueError):
        return False, None, "non_finite"
    if not math.isfinite(value):
        return False, None, "non_finite"
    mantissa = re.split(r"[eE]", token, maxsplit=1)[0]
    if value == 0.0 and any(char in "123456789" for char in mantissa):
        return False, None, "underflow_to_zero"
    if value.is_integer() and abs(value) > SAFE_INTEGER:
        return False, None, "unsafe_integer"
    return True, value, None


def check_numeric_vectors(vectors: list[dict[str, Any]]) -> tuple[list[str], int]:
    failures: list[str] = []
    checks = 0
    for vector in vectors:
        parsed = [numeric_token_value(token) for token in vector["tokens"]]
        expected_accept = vector.get("accept", True)
        checks += len(parsed)
        if any(result[0] != expected_accept for result in parsed):
            failures.append(f"{vector['id']}: numeric acceptance expected {expected_accept}, got {[r[0] for r in parsed]}")
            continue
        if "sameValue" in vector and all(result[0] for result in parsed):
            same = all(result[1] == parsed[0][1] for result in parsed[1:])
            checks += 1
            if same != vector["sameValue"]:
                failures.append(f"{vector['id']}: sameValue expected {vector['sameValue']}, got {same}")
        if "canonical" in vector and parsed[0][0]:
            canonical = "0" if parsed[0][1] == 0.0 else repr(parsed[0][1])
            checks += 1
            if canonical != vector["canonical"]:
                failures.append(f"{vector['id']}: canonical expected {vector['canonical']!r}, got {canonical!r}")
        if "exponentMagnitudeAccepted" in vector:
            lexical = []
            for token in vector["tokens"]:
                match = EXPONENT.search(token)
                lexical.append(not (match and abs(int(match.group(1))) > MAX_EXPONENT_MAGNITUDE))
            checks += len(lexical)
            if any(value != vector["exponentMagnitudeAccepted"] for value in lexical):
                failures.append(f"{vector['id']}: exponent lexical acceptance expected {vector['exponentMagnitudeAccepted']}, got {lexical}")
        if "reason" in vector and not expected_accept:
            reasons = {result[2] for result in parsed if not result[0]}
            if vector["reason"] == "non_finite_or_underflow_to_zero":
                valid_reasons = {"non_finite", "underflow_to_zero"}
                checks += 1
                if not reasons or not reasons <= valid_reasons:
                    failures.append(f"{vector['id']}: unexpected rejection reasons {sorted(str(r) for r in reasons)}")
            else:
                checks += 1
                if len(reasons) != 1 or vector["reason"] not in reasons:
                    failures.append(f"{vector['id']}: rejection reason expected {vector['reason']}, got {sorted(str(r) for r in reasons)}")
    return failures, checks


def main() -> int:
    cases = json.loads(VECTORS.read_text(encoding="utf-8"))
    numeric_cases = json.loads(NUMERIC_VECTORS.read_text(encoding="utf-8"))
    failures, checks = check_numeric_vectors(numeric_cases["numericVectors"])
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
                failures.append(f"{vector['id']}: instance {case['value']!r}: expected {case['valid']}, got {actual}")
    if failures:
        print("FAIL")
        print("\n".join(f"- {failure}" for failure in failures))
        return 1
    print(f"PASS: {len(numeric_cases['numericVectors'])} numeric vectors, {len(cases['vectors'])} schema vectors; {checks} checks")
    print("Validator: Python jsonschema Draft202012Validator (single implementation; not cross-language proof)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
