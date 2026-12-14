# Yami Router specification

## Launcher contract

On Linux, start `yami-router <parent-pid>` from the owning process's main thread. Keep that process alive. Send one UTF-8 JSON line to the router's standard input (at most 256 KiB including the newline) and close the pipe:

```json
{"socket":"/path/in/private-directory/router.sock","journal":"/path/to/router.jsonl","owner":"host","token":"REPLACE_WITH_A_FRESH_64_CHARACTER_HEX_TOKEN","modules":{}}
```

- Create a private writable socket directory and the journal's parent directory first. Use a free socket pathname shorter than 108 bytes on Linux and valid from the launcher's working directory. The router binds it and sets mode `0600`.
- Generate a fresh cryptographically random owner token, for example by encoding 32 random bytes as hex. The router accepts tokens of 32–128 bytes. Do not pass tokens on the command line. `modules` uses the same `command`, `access`, and `restart_limit` fields as the [module guide](../MODULE-GUIDE.md); its keys cannot include the owner ID.
- Read `ready\n` from stdout before connecting. EOF or an unexpected line indicates startup failure. Readiness here means the socket is bound and startup configuration was accepted; it says nothing about module readiness. The owner uses the same `Hello` as any client but has all access permissions and may write instance-lifetime variables.
- For normal shutdown, send `SIGTERM` to the router and await process exit before removing its temporary directory. The router signals the process groups of live managed modules, allows 500 ms, then sends `SIGKILL` to those groups. For abnormal shutdown the router and each direct module arm Linux parent-death signals and check the parent PID. This does not guarantee cleanup of grandchildren or processes that left their group.

## Wire behavior

The service and message layouts are defined by [`router_link.proto`](protocol/router_link.proto). See the [module guide](../MODULE-GUIDE.md) for client behavior, limits, and the distinction between queueing and execution. The server authorizes operations and publications by the authenticated participant name, not by any role or field in a JSON payload. Operations are fixed by `Hello` for that connection; subscriptions can change without reconnecting.

The router owns no durable application state. It appends JSONL diagnostics with `time_unix_ms`, `outcome`, `action`, and `details`, without credentials, complete payloads, or command arguments. It cannot start if it cannot open the journal. A later write failure is reported to stderr and does not roll back a message or invocation. The journal is not replayed and is not a receipt of application processing.
