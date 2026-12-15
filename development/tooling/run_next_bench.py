#!/usr/bin/env python3
"""Run one RouterLink Next benchmark cell against a prepared local router."""

import argparse
import asyncio
from contextlib import AsyncExitStack, ExitStack, contextmanager
from dataclasses import dataclass, field
import hashlib
from importlib.metadata import version
import json
import os
from pathlib import Path
import platform
import re
import sys
import threading
from time import perf_counter_ns

import grpc

from yami import client_next, router_link_next_pb2 as wire

from generate_next_bench_corpus import GENERATOR_VERSION, PROFILES, SEED, json_bytes
from next_bench_memory import resident_memory
from summarize_next_bench_metrics import TIMEOUT_NS


SECOND = 1_000_000_000
SLOT_NS = SECOND // 100
SUBSCRIPTION = {"next_bench": {"sample": True}}
ROLES = ("reader", "writer", "publisher", "subscriber", "shared")
LOADED = ("P0", "RP", "RWP")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def address(*path):
    value = True
    for key in reversed(path):
        value = {key: value}
    return value


@dataclass
class Fixture:
    path: dict
    values: tuple
    hashes: tuple


class BenchmarkError(Exception):
    """Static error text that is safe to show without exception details."""


class BadPayload(Exception):
    pass


def fixtures(directory, profile, load):
    manifest_bytes = (directory / "manifest.json").read_bytes()
    manifest = json.loads(manifest_bytes)
    if manifest["generator_version"] != GENERATOR_VERSION or manifest["seed"] != SEED:
        raise BenchmarkError("unsupported corpus manifest")
    items = {}
    for name in PROFILES if load in LOADED else (profile,):
        scalar = load == "scalar"
        kind = "scalar" if scalar else "history"
        values, hashes = [], []
        for revision in ("A", "B"):
            spec = manifest["profiles"][name][revision][kind]
            data = (directory / f"{kind}-{name}-{revision}.json").read_bytes()
            checksum = digest(data)
            if checksum != spec["sha256"] or len(data) != spec["json_bytes"]:
                raise BenchmarkError("fixture differs from its manifest")
            value = json.loads(data)
            valid_size = len(data) > client_next.MAX_FRAME if scalar else len(data) == PROFILES[name]
            if not valid_size or not isinstance(value, str if scalar else list):
                raise BenchmarkError("invalid fixture size or type")
            values.append(value)
            hashes.append(checksum)
        if hashes[0] == hashes[1]:
            raise BenchmarkError("fixture versions must differ")
        root = ("chat", "sessions", "bench")
        path = address(*root, "profiles", name, kind) if load in LOADED else address(*root, kind)
        items[name] = Fixture(path, tuple(values), tuple(hashes))
    return items, digest(manifest_bytes)


def state_entry(document):
    if isinstance(document, dict):
        results = document.get("results")
        if isinstance(results, list) and len(results) == 1 and isinstance(results[0], dict):
            return results[0]
    raise BadPayload


def verify_read(document, hashes):
    entry = state_entry(document)
    if entry.get("status") != "ok" or "value" not in entry:
        raise BadPayload
    try:
        checksum = digest(json_bytes(entry["value"]))
    except (TypeError, ValueError, RecursionError) as error:
        raise BadPayload from error
    if checksum not in hashes:
        raise BadPayload


def before_deadline(start):
    return asyncio.timeout(max(0, (start + TIMEOUT_NS - perf_counter_ns()) / SECOND))


async def wait_until(deadline):
    while (remaining := deadline - perf_counter_ns()) > 0:
        await asyncio.sleep(remaining / SECOND)


def operation_row(op, start, end, status, **fields):
    return {"kind": "op", "op": op, "at_ns": start, "elapsed_ns": end - start, "status": status, **fields}


def failure_status(error):
    if isinstance(error, asyncio.TimeoutError):
        return "timeout"
    if isinstance(error, client_next.RequestRejected):
        return "rejected"
    if isinstance(error, client_next.ProtocolError) or isinstance(error.__cause__, client_next.ProtocolError):
        return "bad_payload"
    if isinstance(error, client_next.ConnectionClosed):
        return "disconnect"
    if isinstance(error, client_next.OutcomeUnknown):
        return "lost"
    if isinstance(error, BadPayload):
        return "bad_payload"
    raise error


@dataclass
class StateTrace:
    sent: list = field(default_factory=list)
    parts: list = field(default_factory=list)
    parsed: int | None = None


class StateTraffic:
    def __init__(self, peer):
        self.peer = peer
        self.pending = {}
        peer._state_observer = self.observe

    def observe(self, event, request_id, size, last):
        trace = self.pending.get(request_id)
        if trace is None:
            return
        if event == "send":
            trace.sent.append(size)
        elif event == "part":
            trace.parts.append((perf_counter_ns(), size, last))
        elif event == "parsed":
            trace.parsed = perf_counter_ns()

    async def operation(self, op, fixture, revision=0, *, hashes=None):
        trace = StateTrace()
        if op == "write":
            submit = self.peer.state_write
            arguments = [{"address": fixture.path, "value": fixture.values[revision]}]
        else:
            submit = self.peer.state_read
            arguments = [fixture.path]
        ticket = None
        start = perf_counter_ns()
        try:
            async with before_deadline(start):
                ticket = submit(arguments)
                self.pending[ticket.request_id] = trace
                result = await ticket.result()
            if trace.parsed is None or not trace.parts or not trace.parts[-1][2]:
                raise BenchmarkError("state observer missed a result")
            if trace.parsed >= start + TIMEOUT_NS:
                raise TimeoutError
            if op == "read":
                await asyncio.to_thread(verify_read, result, fixture.hashes if hashes is None else hashes)
            elif state_entry(result).get("status") != "ok":
                return operation_row(op, start, trace.parsed, "rejected")
        except (TimeoutError, client_next.RequestRejected, client_next.ConnectionClosed,
                client_next.OutcomeUnknown, BadPayload) as error:
            status = failure_status(error)
            if status == "timeout":
                await wait_until(start + TIMEOUT_NS)
            return operation_row(op, start, perf_counter_ns(), status)
        finally:
            if ticket is not None:
                self.pending.pop(ticket.request_id, None)
        response = [size for _, size, _ in trace.parts]
        fields = {
            "parts": len(response), "frame_bytes": trace.sent + response,
            "request_frame_bytes": trace.sent, "result_frame_bytes": response,
            "wire_bytes": sum(trace.sent) + sum(response),
        }
        if op == "read":
            fields.update(first_ns=trace.parts[0][0] - start, last_part_ns=trace.parts[-1][0] - start)
        return operation_row(op, start, trace.parsed, "ok", **fields)


def publication(seq):
    message = {"next_bench": {"sample": {"seq": seq, "pad": ""}}}
    message["next_bench"]["sample"]["pad"] = "x" * (256 - len(json_bytes(message)))
    return message


@dataclass
class Slot:
    start: int
    send: int
    delivered: asyncio.Future
    payload: dict
    duplicate: bool = False


class PublicationDiagnostic:
    """Bounded, in-memory observations written after the workload stops."""

    def __init__(self, limit=24000):
        self.limit = limit
        self.rows = []
        self.omitted = 0
        self.closures = {}

    def record(self, event, at_ns, **fields):
        if len(self.rows) == self.limit:
            self.omitted += 1
            return
        self.rows.append({"event": event, "at_ns": at_ns, **fields})

    def peer_closed(self, role, error):
        if role in self.closures:
            return
        row = {"event": "peer_closed_observed", "role": role, "at_ns": perf_counter_ns()}
        cause = error.__cause__
        if isinstance(cause, grpc.aio.AioRpcError):
            row.update(cause="grpc", code=cause.code().name)
            if cause.details() == "outbound queue full":
                row["reason"] = "outbound_queue_full"
        elif isinstance(cause, client_next.ProtocolError):
            row["cause"] = "protocol_error"
        elif isinstance(cause, client_next.ConnectionClosed):
            message = cause.args[0] if len(cause.args) == 1 and isinstance(cause.args[0], str) else None
            row["cause"] = {
                "router ended Connect": "rpc_eof",
                "Next delivery queue is full": "delivery_queue_full",
                "Next peer_changed queue is full": "presence_queue_full",
            }.get(message, "connection_closed")
        elif isinstance(cause, asyncio.CancelledError):
            row["cause"] = "cancelled"
        else:
            row["cause"] = "unavailable" if cause is None else "other"
        self.closures[role] = row

    def write(self, output, identity):
        header = {"event": "diagnostic", "scored": False, "omitted": self.omitted}
        write_rows(output, identity, (header,))
        write_rows(output, identity, self.rows)
        write_rows(output, identity, self.closures.values())


class PublicationTraffic:
    def __init__(self, publisher, subscriber, name, limit, diagnostic=None):
        self.publisher = publisher
        self.subscriber = subscriber
        self.source = (name, publisher.generation)
        self.limit = limit
        self.pending = {}
        self.finished = {}
        self.unmatched = 0
        self.diagnostic = diagnostic

    async def receive(self):
        try:
            async for event in self.subscriber.deliveries():
                try:
                    value = json.loads(event.json.decode("utf-8"))
                    seq = value["next_bench"]["sample"]["seq"]
                    if type(seq) is not int:
                        raise ValueError
                except (ValueError, TypeError, KeyError, RecursionError):
                    self.unmatched += 1
                    continue
                end = perf_counter_ns()
                slot = self.pending.get(seq)
                if self.diagnostic is not None:
                    self.diagnostic.record("delivery_observed", end, seq=seq,
                                           pending=slot is not None, finished=seq in self.finished)
                if seq in self.finished:
                    row = self.finished[seq]
                    if row["status"] == "ok":
                        row["status"] = "duplicate"
                        row.pop("send_ns", None)
                    elif row["status"] != "duplicate":
                        self.unmatched += 1
                elif slot is None:
                    self.unmatched += 1
                elif slot.delivered.done():
                    slot.duplicate = True
                else:
                    valid = (len(event.json) == 256 and value == slot.payload
                             and (event.sender, event.sender_generation) == self.source)
                    slot.delivered.set_result(("ok" if valid else "bad_payload", end))
        except client_next.ConnectionClosed:
            pass
        finally:
            for slot in self.pending.values():
                if not slot.delivered.done():
                    slot.delivered.set_result(("disconnect", perf_counter_ns()))

    @staticmethod
    def row(op, seq, slot, end, status):
        fields = {"seq": seq}
        if status == "ok":
            fields["send_ns"] = slot.send - slot.start
        return operation_row(op, slot.start, end, status, **fields)

    async def ack(self, ticket, seq, slot):
        try:
            async with before_deadline(slot.start):
                ack = await ticket.result()
            end = perf_counter_ns()
            status = "ok" if ack.queued == 1 and not ack.skipped else "lost"
            if end >= slot.start + TIMEOUT_NS:
                status = "timeout"
            if self.diagnostic is not None:
                self.diagnostic.record("ack_observed", end, seq=seq, request_id=ticket.request_id,
                                       queued=ack.queued, skipped=ack.skipped, status=status)
        except (TimeoutError, client_next.ConnectionClosed, client_next.RequestRejected,
                client_next.OutcomeUnknown) as error:
            end, status = perf_counter_ns(), failure_status(error)
            if status == "timeout":
                await wait_until(slot.start + TIMEOUT_NS)
                end = perf_counter_ns()
            if self.diagnostic is not None:
                code = error.code if isinstance(error, client_next.RequestRejected) else None
                self.diagnostic.record("ack_wait_failed", end, seq=seq, request_id=ticket.request_id,
                                       status=status, request_error_code=code)
        return self.row("publish_ack", seq, slot, end, status)

    async def delivery(self, seq, slot):
        try:
            async with before_deadline(slot.start):
                status, end = await asyncio.shield(slot.delivered)
            if end >= slot.start + TIMEOUT_NS:
                status = "timeout"
            elif slot.duplicate and status == "ok":
                status = "duplicate"
        except TimeoutError:
            await wait_until(slot.start + TIMEOUT_NS)
            end, status = perf_counter_ns(), "timeout"
        row = self.row("publish_delivery", seq, slot, end, status)
        self.finished[seq] = row
        if self.diagnostic is not None:
            self.diagnostic.record("delivery_wait_finished", end, seq=seq, status=status)
        return row

    async def track(self, ticket, seq, slot, rows):
        try:
            rows.extend(await asyncio.gather(self.ack(ticket, seq, slot), self.delivery(seq, slot)))
        finally:
            self.pending.pop(seq)

    async def run(self, start, slots, seq_base, rows):
        async with asyncio.TaskGroup() as tasks:
            for index in range(slots):
                planned = start + index * SLOT_NS
                await wait_until(planned)
                seq = seq_base + index
                payload = publication(seq)
                now = perf_counter_ns()
                if self.diagnostic is not None:
                    self.diagnostic.record("slot", now, seq=seq, planned_ns=planned,
                                           pending=len(self.pending))
                if len(self.pending) >= self.limit or now >= planned + TIMEOUT_NS:
                    status = "not_sent"
                    reason = "slot_limit" if len(self.pending) >= self.limit else "slot_deadline"
                elif self.publisher.closed.is_set() or self.subscriber.closed.is_set():
                    status = "disconnect"
                    reason = "peer_already_closed"
                else:
                    slot = Slot(planned, now, asyncio.get_running_loop().create_future(), payload)
                    try:
                        ticket = self.publisher.publish(payload)
                    except client_next.ConnectionClosed:
                        status = "disconnect"
                        reason = "submit_closed"
                    except RuntimeError as error:
                        if str(error) != "too many pending Next commands":
                            raise
                        status = "not_sent"
                        reason = "peer_pending_limit"
                    else:
                        if self.diagnostic is not None:
                            self.diagnostic.record("submitted", perf_counter_ns(), seq=seq,
                                                   request_id=ticket.request_id, submit_started_ns=now)
                        self.pending[seq] = slot
                        tasks.create_task(self.track(ticket, seq, slot, rows))
                        continue
                if self.diagnostic is not None:
                    self.diagnostic.record("not_submitted", now, seq=seq, reason=reason)
                rows.extend(operation_row(op, planned, now, status, seq=seq)
                            for op in ("publish_ack", "publish_delivery"))


@contextmanager
def memory_samples(router_pid, rows):
    with ExitStack() as stack:
        sources = {role: stack.enter_context(resident_memory(pid))
                   for role, pid in (("router", router_pid), ("client", os.getpid()))}
        errors = []
        stop = threading.Event()

        def collect(phase):
            for role, sample in sources.items():
                rss, hwm = sample()
                rows.append({"kind": "mem", "role": role, "phase": phase,
                             "at_ns": perf_counter_ns(), "rss_bytes": rss, "hwm_bytes": hwm})

        def sample_loop():
            try:
                while not stop.wait(0.020):
                    collect("sample")
            except OSError as error:
                errors.append(error)

        collect("idle")
        thread = threading.Thread(target=sample_loop, name="next-bench-memory")
        thread.start()
        try:
            yield
        finally:
            stop.set()
            thread.join()
        if errors:
            raise BenchmarkError("process memory sampling failed")
        collect("drain")


def role_map(load, shared):
    if shared:
        return {"reader": "shared", "writer": "shared", "publisher": "shared", "subscriber": "subscriber"}
    if load == "P0":
        return {"publisher": "publisher", "subscriber": "subscriber", "writer": "writer"}
    if load == "R0":
        return {"reader": "reader"}
    if load == "scalar":
        return {"reader": "reader", "writer": "reader"}
    return {role: role for role in ROLES[:-1]}


async def open_peers(stack, args, roles):
    peers = {}
    names = {}
    credentials = {}
    for role in sorted(set(roles.values())):
        prefix = f"YAMI_BENCH_{role.upper()}"
        name, token = os.getenv(f"{prefix}_PARTICIPANT"), os.getenv(f"{prefix}_TOKEN")
        if not name or not token or name in names.values():
            raise BenchmarkError("missing benchmark role credentials or repeated participant")
        names[role], credentials[role] = name, token
    for role, name in names.items():
        peers[role] = await stack.enter_async_context(client_next.Peer(
            args.endpoint, name, credentials[role], part_bytes=args.part_bytes,
            max_pending=1028, max_deliveries=1024,
        ))
    return {role: peers[key] for role, key in roles.items()}, {role: names[key] for role, key in roles.items()}


async def prepare(peer, corpus, seed, rows):
    traffic = StateTraffic(peer)
    for fixture in corpus.values():
        if seed:
            rows.append(await traffic.operation("write", fixture))
            if rows[-1]["status"] != "ok":
                raise BenchmarkError("fixture preparation write failed")
        rows.append(await traffic.operation("read", fixture, hashes=fixture.hashes[:1]))
        if rows[-1]["status"] != "ok":
            raise BenchmarkError("fixture preparation readback differs from version A")


async def drain_presence(peer, *, diagnostic=None, role=None):
    try:
        async for _ in peer.peer_changes():
            pass
    except client_next.ConnectionClosed as error:
        if diagnostic is not None:
            diagnostic.peer_closed(role, error)


async def activate_peers(peers, names):
    async with asyncio.timeout(TIMEOUT_NS / SECOND):
        for peer in set(peers.values()):
            ack = await peer.activate().result()
            if ack.status != wire.CHANGE_STATUS_OK:
                raise BenchmarkError("activation was not acknowledged")
        while True:
            if any(peer.closed.is_set() for peer in peers.values()):
                raise BenchmarkError("Connect closed during activation")
            if all(peer.peers[names[role]].phase == wire.PHASE_ACTIVE for role, peer in peers.items()):
                break
            await asyncio.sleep(0.001)


async def state_window(traffic, op, fixture, deadline, rows, *, hashes=None, revision=1):
    while perf_counter_ns() < deadline:
        row = await traffic.operation(op, fixture, revision, hashes=hashes)
        rows.append(row)
        revision ^= 1
        if row["status"] != "ok":
            # A local timeout does not cancel a wire operation. Never overlap
            # an unresolved state request with a new one in the same role.
            break
        await asyncio.sleep(0)


async def loaded_window(args, publication_traffic, reader, writer, fixture, slots, seq, rows, *, revision=1):
    start = perf_counter_ns()
    deadline = start + slots * SLOT_NS
    async with asyncio.TaskGroup() as group:
        group.create_task(publication_traffic.run(start, slots, seq, rows))
        if args.load != "P0":
            hashes = fixture.hashes[:1] if args.load == "RP" else None
            group.create_task(state_window(reader, "read", fixture, deadline, rows, hashes=hashes))
        if args.load == "RWP":
            group.create_task(state_window(writer, "write", fixture, deadline, rows, revision=revision))
    await wait_until(deadline)
    return slots * SLOT_NS


async def serial(args, reader, writer, fixture, rows, cycles, *, offset=0):
    for index in range(offset, offset + cycles):
        revision = (index + 1) % 2 if args.load == "scalar" else 0
        if args.load == "scalar":
            rows.append(await writer.operation("write", fixture, revision))
            if rows[-1]["status"] != "ok":
                break
        rows.append(await reader.operation("read", fixture, hashes=(fixture.hashes[revision],)))
        if rows[-1]["status"] != "ok":
            break


async def benchmark(args, corpus, run, *, preparation=None, warmup=None, diagnostic=None):
    rows = []
    preparation = [] if preparation is None else preparation
    warmup = [] if warmup is None else warmup
    fixture = corpus[args.profile]
    async with AsyncExitStack() as stack:
        peers, names = await open_peers(stack, args, role_map(args.load, args.shared))
        if diagnostic is None:
            tasks = [asyncio.create_task(drain_presence(peer)) for peer in set(peers.values())]
        else:  # Diagnostic CLI accepts only separate Connects.
            tasks = [asyncio.create_task(drain_presence(peer, diagnostic=diagnostic, role=role))
                     for role, peer in peers.items()]
        try:
            if args.load in LOADED:
                async with asyncio.timeout(TIMEOUT_NS / SECOND):
                    ack = await peers["subscriber"].subscribe(SUBSCRIPTION).result()
                    if ack.status not in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NO_CHANGE):
                        raise BenchmarkError("subscription was not acknowledged")
                publications = PublicationTraffic(peers["publisher"], peers["subscriber"], names["publisher"],
                                                  1024, diagnostic)
                tasks.append(asyncio.create_task(publications.receive()))
            await activate_peers(peers, names)
            await prepare(peers.get("writer", peers.get("reader")), corpus, args.seed, preparation)
            state_peers = {peers[role] for role in ("reader", "writer") if role in peers}
            traces = {peer: StateTraffic(peer) for peer in state_peers}
            reader, writer = traces.get(peers.get("reader")), traces.get(peers.get("writer"))
            # Take idle after seed verification and before generating load.
            with memory_samples(args.router_pid, rows):
                if args.load in LOADED:
                    await loaded_window(args, publications, reader, writer, fixture, args.warmup, 0, warmup)
                    run["warmup_unmatched_deliveries"] = publications.unmatched
                    if publications.unmatched or any(row["status"] != "ok" for row in warmup):
                        raise BenchmarkError("publication or state error during warmup")
                    revision = 1 ^ (sum(row["op"] == "write" for row in warmup) % 2)
                    run["window_ns"] = await loaded_window(
                        args, publications, reader, writer, fixture, args.count, args.warmup, rows, revision=revision,
                    )
                    # Allow an immediately late duplicate to be recorded even
                    # after the final ack/delivery pair has completed.
                    await asyncio.sleep(0.020)
                    run["unmatched_deliveries"] = publications.unmatched
                else:
                    await serial(args, reader, writer, fixture, warmup, args.warmup)
                    if any(row["status"] != "ok" for row in warmup):
                        raise BenchmarkError("state error during warmup")
                    start = perf_counter_ns()
                    await serial(args, reader, writer, fixture, rows, args.count, offset=args.warmup)
                    run["window_ns"] = perf_counter_ns() - start
        finally:
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)
    return [run, *rows]


def file_digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--endpoint", required=True, help="Windows 127.0.0.1:PORT or Linux unix:/absolute/path")
    parser.add_argument("--router-pid", type=int, required=True)
    parser.add_argument("--router-binary", type=Path, required=True, help="exact binary started by the host, for SHA-256")
    parser.add_argument("--package-artifact", type=Path, required=True, help="installed wheel artifact, for SHA-256")
    parser.add_argument("--corpus", type=Path, required=True)
    output = parser.add_mutually_exclusive_group(required=True)
    output.add_argument("--output", type=Path, help="new metrics JSONL file; never overwrites")
    output.add_argument("--diagnostic-output", type=Path,
                        help="new unscored event JSONL for separate RWP/L at 1, 4 or 8 MiB")
    parser.add_argument("--setup-output", type=Path,
                        help="new JSONL file for preparation and warmup evidence, including failed runs")
    parser.add_argument("--load", choices=(*LOADED, "R0", "scalar"), required=True)
    parser.add_argument("--profile", choices=PROFILES, required=True, help="use S as the P0 label")
    parser.add_argument("--part-bytes", type=int, required=True, help="client upload part target; match router setup")
    parser.add_argument("--variant", required=True, help="short public experiment label")
    parser.add_argument("--repeat", type=int, required=True)
    parser.add_argument("--order-seed", type=int, required=True, help="seed used by the external run scheduler")
    parser.add_argument("--shared", action="store_true", help="RWP M/L: reader, writer and publisher share a Connect")
    parser.add_argument("--warmup", type=int, help="warmup read/write cycles or publication slots")
    parser.add_argument("--count", type=int, help="measured read/write cycles or publication slots")
    preparation = parser.add_mutually_exclusive_group(required=True)
    preparation.add_argument("--seed", action="store_true", help="seed version A in the dedicated benchmark branches")
    preparation.add_argument("--verify-prepared", action="store_true", help="read and verify preloaded version A")
    args = parser.parse_args()
    if sys.platform == "win32":
        target = re.fullmatch(r"127\.0\.0\.1:([0-9]{1,5})", args.endpoint)
        valid = target and 1 <= int(target[1]) <= 65535
    else:
        valid = sys.platform == "linux" and args.endpoint.startswith("unix:/") and len(args.endpoint) > 6
    if not valid:
        parser.error("expected a supported local endpoint")
    if not (1 <= args.part_bytes <= client_next.MAX_FRAME and args.router_pid > 0 and args.repeat > 0):
        parser.error("invalid part size, PID or repeat")
    if args.router_pid == os.getpid():
        parser.error("router PID must differ from the benchmark process PID")
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,63}", args.variant):
        parser.error("invalid variant label")
    if (args.load == "P0" and args.profile != "S") or (args.load == "scalar" and args.profile != "L"):
        parser.error("P0 uses profile S, scalar uses profile L")
    if args.shared and (args.load != "RWP" or args.profile not in ("M", "L")):
        parser.error("shared mode applies only to RWP M/L")
    if args.count is None:
        args.count = 3000 if args.load in LOADED else 200 if args.load == "R0" else 1
    if args.warmup is None:
        args.warmup = 1000 if args.load in LOADED else 20 if args.load == "R0" else 0
    if args.count < 1 or args.warmup < 0:
        parser.error("count must be positive and warmup nonnegative")
    if args.diagnostic_output is not None and (
        args.setup_output is not None or (args.load, args.profile, args.shared) != ("RWP", "L", False)
        or args.part_bytes not in (1048576, 4194304, 8388608)
    ):
        parser.error("--diagnostic-output is for separate RWP/L at 1, 4 or 8 MiB without --setup-output")
    if (args.diagnostic_output or args.output).exists():
        parser.error("output already exists")
    if args.setup_output is not None and (args.setup_output.exists()
                                          or args.setup_output.resolve() == args.output.resolve()):
        parser.error("setup output must be a separate new file")
    return args


def write_rows(output, identity, rows):
    for row in rows:
        output.write(json.dumps(identity | row, separators=(",", ":")) + "\n")


def run_benchmark(args, corpus, run, identity):
    if args.diagnostic_output is not None:
        diagnostic = PublicationDiagnostic()
        trace_identity = {key: value for key, value in identity.items() if key != "variant"}
        with args.diagnostic_output.open("x", encoding="utf-8", newline="\n") as output:
            try:
                return asyncio.run(benchmark(args, corpus, run, diagnostic=diagnostic))
            finally:
                diagnostic.write(output, trace_identity)
    if args.setup_output is None:
        return asyncio.run(benchmark(args, corpus, run))

    preparation, warmup = [], []
    with args.setup_output.open("x", encoding="utf-8", newline="\n") as output:
        try:
            return asyncio.run(benchmark(args, corpus, run, preparation=preparation, warmup=warmup))
        finally:
            if "warmup_unmatched_deliveries" in run:
                write_rows(output, identity, [{"kind": "setup", "phase": "warmup",
                                               "unmatched_deliveries": run["warmup_unmatched_deliveries"]}])
            for phase, rows in (("preparation", preparation), ("warmup", warmup)):
                write_rows(output, identity | {"phase": phase}, rows)


def main():
    args = parse_args()
    identity = {"os": platform.system(), "profile": args.profile, "load": args.load,
                "part_bytes": args.part_bytes, "variant": args.variant + (":shared" if args.shared else ""),
                "repeat": args.repeat}
    try:
        corpus, manifest_sha = fixtures(args.corpus, args.profile, args.load)
        run = {"kind": "run", "transport": "uds" if sys.platform == "linux" else "loopback_tcp",
               "python": platform.python_version(), "grpcio": version("grpcio"), "protobuf": version("protobuf"),
               "os_release": platform.release(), "architecture": platform.machine(), "logical_cpu_count": os.cpu_count(),
               "compression": "none", "corpus_manifest_sha256": manifest_sha,
               "binary_sha256": file_digest(args.router_binary), "package_sha256": file_digest(args.package_artifact),
               "order_seed": args.order_seed, "shared": args.shared, "warmup": args.warmup, "count": args.count,
               "preparation": "seed" if args.seed else "verify_prepared"}
        rows = run_benchmark(args, corpus, run, identity)
        if args.output is not None:
            with args.output.open("x", encoding="utf-8", newline="\n") as output:
                write_rows(output, identity, rows)
    except BenchmarkError as error:
        print(f"benchmark failed: {error}", file=sys.stderr)
        return 1
    except Exception as error:
        # Do not render gRPC details, tracebacks, paths, or provisioned credentials.
        print(f"benchmark failed: {type(error).__name__}", file=sys.stderr)
        return 1
    return int(run.get("unmatched_deliveries", 0) > 0 or any(
        row["kind"] == "op" and row["status"] != "ok" for row in rows
    ))


if __name__ == "__main__":
    sys.exit(main())
