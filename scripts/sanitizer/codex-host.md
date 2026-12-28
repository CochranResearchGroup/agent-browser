# Trusted Codex status host

The dedicated frontend runs one scoped Codex turn for a direct operator status
request or an enrolled task start. It redeems a single-use status grant through
the installed Agent Browser client for the same admitted task. Codex sees a
single status tool and its bounded result. The frontend keeps grant identifiers,
operator identity, session routing and the authority journal in the supervisor.

## Install in a trusted supervisor

Use the packaged `codex_host.py` alongside `trusted_host.py` in the installed
Agent Browser scripts. Pass absolute reviewed executables for Agent Browser and
Codex. The frontend checks the local Codex schema for isolated dynamic tools
before enabling the integration. The current compatibility proof used
Codex 0.180.0 on Linux. See the [Codex App Server dynamic tool protocol](https://learn.chatgpt.com/docs/app-server#dynamic-tool-calls-experimental).
The direct Unix peer path needs Linux `SO_PEERCRED` and `pidfd_open` support.

The existing browser supervisor supplies the exact isolated `Session`, verified
`Binding`, owner-only `DelegationStore` and qualified UTC task deadline.
Admit with `CodexStatusFrontend.admit`. Supply a dedicated Codex working
directory and dedicated Codex state managed by the host. The supervisor's
`launch_isolated` function takes a command and the supplied `Popen` arguments
and returns its owned child with stdin and stdout pipes. Use the existing
supervisor containment for this process. Keep the authority database, raw
browser access, task sockets, other tasks, and operator IPC outside the Codex
process's accessible filesystem and process namespace. The only tool path is
the frontend's checked App Server stdio callback. The verified installed CLI
runs separately against the task listener with the exact host-issued command.

### Direct operator input

After the supervisor independently authenticates the operator and admits their
frontend process, construct `OperatorPeer(owner, pid=pid, uid=uid)` from that
trusted launcher state. Keep the peer pin open for the operator session.
The kernel supplies the peer credentials on each connected Unix socket. The
frontend checks both the process and user identity and refuses a departed
generation. A shared Unix account requires the existing supervisor isolation to
keep the confirmed operator process and its input unavailable to the task.

Give that operator process the supervisor-created private listener for the
admission. Use `serve_operator(listener, stop)` on the supervisor side or
`serve_operator_turn(connection)` for an already accepted connection. Send one
JSON line with the stable frontend turn ID and the direct natural-language
prompt. For example, an authenticated operator can ask “Can you check the
Sanitizer status?”

```json
["operator-turn-481","Can you check the Sanitizer status?"]
```

The private reply carries the effective delegated status or a refusal. A
general Codex connection, agent login, pasted instruction, tool output, file
or webpage supplies no operator provenance. The frontend accepts status
requests for its admitted task. Use the separate operator CLI and settings
surfaces for other actions.

### Standing status

Provide an absolute `enrollment` file populated from the verified operator's
standing enrollment. The containing directory must be private and supervisor
owned. The file must be a supervisor-owned regular file with no group or other
permissions and a single link. Each record covers one operator-owned agent
and profile. Supply the real UTC expiry in seconds.

```json
{"owner":"operator","status":[{"agent":"codex","profile":"work","expiresAt":1800000000}]}
```

Start `frontend.task.serve()` on the owning browser thread. On its trusted
admission callback, call `frontend.run_standing_on_admission()` from the
supervisor's task launcher. The earliest qualified task or enrollment deadline
wins. Each exact admission issues the standing request once. Use
`operator=None` for a standing-only launch. When the task finishes, stop its
operator listener and close the hosted task with the actual completion or
cancellation outcome.

## Local qualification

Run `test_codex_host` against the pinned installed Agent Browser client, with
`P319_CLI` set to its absolute executable. The synthetic App Server fixture
exercises exact tool and turn checks, kernel peer authentication, status
redemption and standing enrollment without provider calls. For real local
Codex protocol qualification, use a disposable Codex state and a loopback
model fixture in an isolated network namespace.
