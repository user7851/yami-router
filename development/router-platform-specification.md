# Yami Router platform specification (RouterLink Next)

This document describes the standalone Next candidate's process contract. Its production listener registers only `yami.router.v2.RouterLink`; see the [wire reference](protocol/routerlink-next-reference.md) and the [module guide](../MODULE-GUIDE.md). For the released v1 process contract, see the [v0.1.1 platform specification](https://github.com/user7851/yami-router/blob/8704879dee05ae6dc4df9a470da8c3212d228cb2/development/router-platform-specification.md).

## Launcher contract

Both platforms take one newline-terminated UTF-8 JSON bootstrap line on stdin (at most 256 KiB including the newline). Supply `journal`, `owner`, `token`, and `modules`. Create the journal's parent directory first. Generate a fresh cryptographically random owner token, for example 32 random bytes encoded as hex (accepted length: 32–128 bytes); keep it out of argv, profiles and diagnostics. The owner ID cannot appear in `modules`. Each module uses `command`, optional `restart_limit`, and Next `access` as described in the [module guide](../MODULE-GUIDE.md#install-and-select-a-profile).

Optional top-level `result_part_bytes` is a server-side result chunk target in bytes. It belongs to bootstrap, not a CLI flag or profile. See the [wire reference](protocol/routerlink-next-reference.md#boundaries-transfers-and-failures) for the accepted range and current default.

### Linux

On Linux, start `yami-router <parent-pid>` from the owning process's main thread. Keep that process alive. Include `socket` in the bootstrap object and close stdin after sending the line:

```json
{"socket":"/path/in/private-directory/router.sock","journal":"/path/to/router.jsonl","owner":"host","token":"REPLACE_WITH_A_FRESH_64_CHARACTER_HEX_TOKEN","modules":{}}
```

- Create a private writable socket directory first. Use a free socket pathname shorter than 108 bytes and valid from the launcher's working directory. The router binds it and sets mode `0600`.
- Read `ready\n` from stdout before connecting to `unix:<socket>`. EOF or an unexpected line indicates startup failure. Process readiness means the socket is bound and bootstrap was accepted; it says nothing about module readiness.
- For normal shutdown, send `SIGTERM` to the router and await process exit before removing its temporary directory. The router signals the process groups of live managed modules, allows 500 ms, then sends `SIGKILL` to those groups. For abnormal shutdown the router and each direct module arm Linux parent-death signals and check the parent PID. This does not guarantee cleanup of grandchildren or processes that left their group.

### Windows

- Start `yami-router.exe` without arguments, piping stdin and stdout. Send the same newline-terminated JSON bootstrap, omitting `socket`. Flush stdin but keep the write end open for the lifetime of the instance. Do not pass or inherit that write handle into another process.
- Read `ready 127.0.0.1:<port>` from stdout. The router binds only to IPv4 loopback and lets Windows select the port. The owner uses that address; managed modules get it in `YAMI_ADDRESS` along with their usual credentials.
- Close the stdin pipe and wait for the router to exit. EOF (including when the owner exits or is killed) starts shutdown. The router terminates managed processes; a Windows Job Object kills remaining job members when the router exits, including after a router crash. Startup fails if the router cannot join its own job, which can happen under a host that restricts nested jobs.

## Managed processes and transport

Both transports use local gRPC without TLS, with authority `localhost`. Workers inherit the working directory, receive empty stdin, have stdout discarded and stderr inherited. They get `YAMI_PARTICIPANT`, `YAMI_TOKEN`, and `YAMI_SOCKET` (Linux pathname) or `YAMI_ADDRESS` (Windows target). A supervised restart gets a fresh credential; a live worker can reuse its credential for a new Connect after the previous one ends.

`Hello` authenticates a participant; `Ready` acknowledges Connect. Workers install subscriptions and await acknowledgments before activation, then advertise operations with `Activate`. The owner is unrestricted by module access lists. For wire details and limits, use [`router_link_next.proto`](protocol/router_link_next.proto) and the [wire reference](protocol/routerlink-next-reference.md).

The router owns no durable application state. It appends JSONL diagnostics with `time_unix_ms`, `outcome`, `action`, and `details`, without credentials, complete payloads, or command arguments. It cannot start if it cannot open the journal. A later write failure is reported to stderr and does not roll back a message or invocation. The journal is not replayed and is not a receipt of application processing.
