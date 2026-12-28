# RouterTransition distribution reference

The release distribution uses `router_transition.proto`, whose bidirectional
stream is `yami.router.transition.RouterTransition/Connect`. Use the archive
and IDL from the same release. The archive contains the executable and
third-party notices; its SHA-256 checksum, IDL and manifest are companion files.
Client SDKs are distributed separately.

## Check a clean installation

Compare the archive's SHA-256 hash with its `.sha256` companion before
extraction (`sha256sum -c` on Linux, `Get-FileHash -Algorithm SHA256` on
Windows). For a functional check, start the extracted binary with a fresh
database, authenticate a controller, and write and read back a value through
the stream defined by `router_transition.proto`.

## Start a session from a controller

| Platform | Process arguments | Local endpoint |
| --- | --- | --- |
| Linux | `./yami-router --transition-dev <controller-pid>` | Unix socket in a private directory chosen by the controller. |
| Windows | `.\yami-router.exe --transition-dev` | IPv4 loopback address and port emitted by the router. |

These are arguments for the controller to use when spawning the executable
with a stdin pipe. On Linux, supply the PID of the actual parent process; the
router is bound to its lifetime. Send one newline-terminated UTF-8 JSON
bootstrap document of at most 256 KiB through the pipe. A version-1 bootstrap
for a controller-only session supplies absolute
`session_db_path` and `journal_path`, `listener` with an absolute `socket` path
on Linux (empty on Windows), `controller`, `modules`, and `resources`. Start with
a private session directory and a new database path. Supply credentials through
the pipe and keep them out of command-line arguments and logs.

Wait for `ready <endpoint>` before connecting. Use `unix://<socket-path>` on
Linux or the reported `host:port` on Windows as the local gRPC target.
Process readiness indicates local startup; each controller or module must still
authenticate, and a module's readiness has its own protocol exchange. When
shutting down a live session, request `STOP`, wait for `CONTROLLER_STOPPED`, and
then close the controller stream. To terminate the router, send `SIGTERM` on
Linux or close the bootstrap pipe on Windows. Keep that pipe open on Windows
for as long as the router should run. The process entry uses local version-1
bootstrap; there is no separate production launcher API. The release does not
require RouterLink v2 files, bindings, or a previous session database.
