#!/usr/bin/env python3
"""Write the synthetic RouterLink Next benchmark corpus and its manifest."""

import argparse
import hashlib
import json
from pathlib import Path


MIB = 1024 * 1024
PROFILES = {"S": 4 * MIB, "M": 12 * MIB, "L": 32 * MIB}
MESSAGE_COUNT = 100
LARGE_FILE_BYTES = 9 * MIB
SMALL_FILE_BYTES = 128
GENERATOR_VERSION = 1
SEED = "yami-next-history-v1"
VERSION_SUFFIXES = {"A": "", "B": ":B"}
HEX_BLOCK_BYTES = 64
TEXT_PREFIX = 'Синтетический текст: "пример" \\ строка\n'
TEXT_PREFIX_BYTES = len(TEXT_PREFIX.encode("utf-8"))


def json_bytes(value: object) -> bytes:
    return json.dumps(
        value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode("utf-8")


def hex_fill(
    profile: str, message_index: int, version: str, start_block: int, length: int
) -> str:
    prefix = f"{SEED}:{profile}:{message_index}:"
    suffix = VERSION_SUFFIXES[version]
    block_count = (length + HEX_BLOCK_BYTES - 1) // HEX_BLOCK_BYTES
    return "".join(
        hashlib.sha256(f"{prefix}{block_index}{suffix}".encode("utf-8")).hexdigest()
        for block_index in range(start_block, start_block + block_count)
    )[:length]


def build_history(profile: str, version: str) -> list[dict]:
    history = []
    file_fill_bytes = 0
    for index in range(MESSAGE_COUNT):
        message = {
            "id": index,
            "role": "user" if index % 2 == 0 else "assistant",
            "text": TEXT_PREFIX,
        }
        if index % 5 == 0:
            message["tool_result"] = {"name": "bench_tool", "text": "synthetic result"}
        if index % 10 == 0:
            size_bytes = (
                LARGE_FILE_BYTES if profile == "L" and index == 0 else SMALL_FILE_BYTES
            )
            message["file_read"] = {
                "path": f"synthetic/file-{index:02d}.txt",
                "size_bytes": size_bytes,
                "text": TEXT_PREFIX,
            }
            file_fill_bytes += size_bytes - TEXT_PREFIX_BYTES
        history.append(message)

    # Insert only ASCII hex/padding after measuring the fixed JSON, so each
    # inserted character increases the serialized size by exactly one byte.
    text_budget = PROFILES[profile] - len(json_bytes(history)) - file_fill_bytes
    per_message, final_padding = divmod(text_budget, MESSAGE_COUNT)
    for message in history:
        index = message["id"]
        text_start_block = 0
        if "file_read" in message:
            file_read = message["file_read"]
            length = file_read["size_bytes"] - TEXT_PREFIX_BYTES
            file_read["text"] += hex_fill(profile, index, version, 0, length)
            # Do not reuse the file text's blocks for the message text.
            text_start_block = (length + HEX_BLOCK_BYTES - 1) // HEX_BLOCK_BYTES
        message["text"] += hex_fill(profile, index, version, text_start_block, per_message)
    history[-1]["text"] += "x" * final_padding
    return history


def write_artifact(output_dir: Path, filename: str, data: bytes) -> dict:
    with (output_dir / filename).open("xb") as stream:
        stream.write(data)
    return {
        "file": filename,
        "json_bytes": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def generate(output_dir: Path) -> None:
    output_dir.mkdir(parents=True, exist_ok=True)
    if any(output_dir.iterdir()):
        raise ValueError("the output directory must be empty")

    manifest = {
        "generator_version": GENERATOR_VERSION,
        "seed": SEED,
        "block_input": f"{SEED}:<profile>:<message-index>:<block-index><version-suffix>",
        "version_suffixes": VERSION_SUFFIXES,
        "history_path": "chat.sessions.bench.history",
        "counts": {"messages": MESSAGE_COUNT, "tool_results": 20, "file_reads": 10},
        "profiles": {},
    }
    for profile, target_bytes in PROFILES.items():
        versions = {}
        for version in VERSION_SUFFIXES:
            history = build_history(profile, version)
            data = json_bytes(history)
            if len(data) != target_bytes:
                raise ValueError(
                    f"{profile}-{version}: expected {target_bytes} JSON bytes, got {len(data)}"
                )
            artifacts = {
                "history": write_artifact(output_dir, f"history-{profile}-{version}.json", data)
            }
            if profile == "L":
                scalar = json_bytes(history[0]["file_read"]["text"])
                artifacts["scalar"] = write_artifact(output_dir, f"scalar-L-{version}.json", scalar)
            versions[version] = artifacts
        manifest["profiles"][profile] = versions

    with (output_dir / "manifest.json").open("xb") as stream:
        stream.write(json_bytes(manifest))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--output-dir", type=Path, required=True, help="new or empty output directory"
    )
    args = parser.parse_args()
    try:
        generate(args.output_dir)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
