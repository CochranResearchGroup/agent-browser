# Standalone Sanitizer operator host

A trusted supervisor can serve setup diagnostics and persistent settings before
creating a browser or selecting a tab. Launch one worker for the authenticated
dashboard owner on Linux. For example, after provisioning the worker's private
directories and trusted profile catalog, use:

```sh
python3 scripts/sanitizer/host_setup.py \
  --owner fixture-owner \
  --operator-socket /run/user/1000/agent-browser-operator/sanitizer.sock \
  --settings /home/fixture-owner/.local/state/agent-browser-operator/sanitizer.db \
  --profile managed-profile \
  --inventory /home/fixture-owner/.config/agent-browser-operator/sanitizer-inventory.json
```

Pass the same socket path as `AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET` to the
dashboard server. Bind the worker to the exact owner principal verified by
dashboard ingress. Keep the socket, its private directory and the database out
of agent access. A shared Unix UID requires the supervisor's existing process
isolation. The launcher supplies each `--profile` from its trusted profile
catalog. Point managed browser supervisors at the same owner-bound settings
database to apply these decisions through the existing settings-aware runtime.
The standalone worker serves setup and settings. For the contextual shield,
construct `host_setup_diagnostics(owner, inventory_path=path)` for
`OperatorSetup` and give it and the shared settings store to the
[dashboard operator adapter](README.md#bind-the-dashboard-shield-to-the-current-tab).
The workspace owner supplies the live tab selection.

Without `--inventory`, setup reports unconfigured and settings remain
available with the standard library. The setup integration flag summarizes the
saved global default and trusted profiles under the master switch. A selected
session supplies its own effective policy. Settings reads and writes need no
management connection, even while a setup request waits for a reply.

Keep the database in persistent state and the socket paths in private runtime
directories. Start only one worker per pair of socket paths. The worker keeps
a private sibling `.lock` file for each socket and reclaims an abandoned socket
after an abrupt exit. Leave lock files in place while workers can start.
During upgrade or rollback, stop the active worker before starting the next
generation with the same database path and owner. The new worker reads the
saved master, default and profile choices, even if Sanitizer is offline.

## Read-only agent discovery

On Unix the worker also publishes a read-only listener in the user's private
`XDG_RUNTIME_DIR` under `agent-browser-sanitizer-status.sock`. Use one worker
per runtime directory. Keep the operator socket and settings in their separate
private directory. Ordinary CLI and MCP clients in the same runtime can read
only the deployment label. The listener accepts no commands. The operator
keeps registration, connectivity and delivery history private.

Without a runtime directory the worker serves only the operator interface.
An absent listener reports unconfigured. A failed probe reports unreachable.
Neither changes protection settings or authorizes browser access.

## Owner inventory

The shared Sanitizer deployment owner supplies the inventory to the trusted
Agent Browser supervisor. A compatible entry requires a reviewed active
deployment from the ASBA supervisor, its application identity, the complete
consumer roster and that deployment's private management listener. The ASBA
SDK's legacy rules configuration, an HTTPS editor and an available management
listener alone cannot establish a shared production delivery binding.

Store the private inventory as JSON at an absolute path in a directory owned
by the worker UID with mode 0700. Publish the file via atomic replacement with
mode 0600. Increment the generation on changes. Use the exact current
Sanitizer revision and the service UID checked by the authenticated local
management client. Provision the socket and access permissions through the
Sanitizer deployment owner. Keep the file and its parent free of symlinks.

```json
{
  "schema": "agent-browser.sanitizer-inventory.v1",
  "owner": "fixture-owner",
  "generation": 1,
  "asbaApplication": "fixture-asba",
  "active": {
    "revision": "0fdb29404f144832a261e99e66e126bd28186e0d",
    "protocol": 1,
    "editorSocket": "/run/user/1000/sanitizer-private/management.sock",
    "serviceUid": 1000
  },
  "previous": null,
  "consumers": [
    {"name": "fixture-asba", "protocols": [1]},
    {"name": "agent-browser", "protocols": [1]}
  ]
}
```

Set `active` to null only when the owner confirms deployment absence.
Provide a retained deployment as `previous: {"revision": "...", "protocol": 1}`
when available. A missing, invalid, or inaccessible file with a configured
path reports unreachable. A lost management connection also reports
unreachable. An incompatible deployment or unrelated consumer roster
requires review by the existing deployment owner. The worker reads inventory
and diagnostics. Deployment changes remain under that owner's control.

Install the matching `sanitizer_editor` client in the worker environment for
the compatible case. The client authenticates the Unix peer and requests only
production `connections`. Diagnostics report Agent Browser registration,
current connectivity and last successful protected delivery separately. The
inventory is checked again before publishing the response. Compatibility
indicates the owner-declared shared deployment and a successful authenticated
diagnostics read. Qualify actual delivery through the protected consumer path.

## Private Native viewer adapter

The owner mounts the ASGI app returned by
`native_provider.native_provider(supervisor, client, origin=origin, token=token, current_lease=resolve)`
on a private loopback listener for the Native gateway. Use a dedicated random
bearer from the owner’s private configuration, the exact HTTPS viewer origin
and the authenticated production management client for this owner. Grant no
agent access to that listener or its configuration. The adapter has no
standalone dashboard, browser launch or desktop control route.

Remote View authenticates the operator and live viewer transport before
asserting its viewer ID. On the browser thread, `resolve(viewer_id)` must
look up the owner’s unique current handoff, slot, viewing generation and
selected page. Return a `NativeLease` with those fields, the asserted viewer
ID and the expected `ViewerSelection`. Return None on ambiguity or revocation.
Derive the selection epoch from the actual selection history, including
switching away and back. Never construct the expected selection from a
request. The provider checks this record against the supervisor before use.
Replacing the viewer transport or changing the page invalidates old editor
contexts. The gateway retains ownership of transport revocation and checks
the lease again before returning a private response.
