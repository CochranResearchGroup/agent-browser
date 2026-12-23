# Supervised browser commands

The trusted supervisor binds one session to a profile. Pass a validated Policy
to Session at construction. Only a trusted operator can call configure.
For ordinary sessions leave the CLI socket unset for full native behavior.
The optional ordinary callback is for trusted hosts that keep a session
open across changes. It must stay bound to that session.

For protected operation call serve on the bound page thread with an absolute
Unix socket in a fresh private directory and a stop event. Supply the socket
to the agent process through AGENT_BROWSER_SANITIZER_SOCKET. Keep the raw
browser, native daemon, debug port, profile, operator viewer and other tools
outside agent access. A process with unrestricted access to the host can
ignore its environment. Refuse admission unless the supervisor controls
these channels. Keep the private directory and socket path session-specific.

The wire format is one newline-terminated JSON array of CLI strings and one
JSON reply per connection. Only a result or a refusal crosses this boundary.
A refusal or timeout cannot establish whether a prior action took effect.
Do not automatically repeat the action.

## Running the trusted host

Use a reviewed matching build of the Sanitizer service and restricted client.
The host protocol here targets Sanitizer revision
0fdb29404f144832a261e99e66e126bd28186e0d. Its hosted editor alone cannot
serve observations. Use the delivery service that owns the active collection,
its StableTime clock, restricted redemption listener and registered application.
The supervisor must bind a fresh agent-browser host identity to the same owner
and session as the grant. Never accept a browser target or policy from the agent.

Construct BrowserHost with that broker, host identity, exclusively bound
Playwright page, redemption socket and a screen authorization callback.
The callback must reject overlays, dialogs and forbidden screens before every
read. Create one IncidentRuntime per browser, with a positive isolation check,
and use open_session for each admitted profile. Pass the host and a mode-aware
permission callback. Register its on_exposure callback alongside operator
notification. The supervisor must invalidate access on isolation loss,
terminate exposed agents and quarantine downstream contexts. Reopen only
after confirmation in a clean context with fresh grants.

Serve OperatorStatus on a different private socket. Bind it to the authenticated
dashboard username, browser identifier, workspace tab identifier and session.
Supply AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET only to the dashboard server.
The superuser status endpoint fails closed on missing bindings. Keep agent
and dashboard credentials separate. Never publish a direct debugger endpoint.

## Local qualification

Use an isolated home and a short private temporary directory. Provide a
synthetic Python environment with the pinned Sanitizer host, restricted client,
editor web dependencies, Playwright and Pillow. Install Stock Chrome and
Tesseract with English data. Set P318_CLI to the absolute branch binary.
Run python3 -m unittest discover -s scripts/sanitizer from the checkout.
Use synthetic collections only. No test needs the owner's rules.

For the installed workflow, point P318_CLI at a disposable development
launcher. Set P318_BACKEND to its installed generation binary for the isolated
HTTP test. Set P318_VIEWER_SHELL to the native web/viewer-shell.html fixture.
Use Remote View revision 8722d047b43f1f8ac6f0c279846cbfb3968384cd for that
file and put its tests directory on PYTHONPATH for administrator_time_observation.
Use the provisioned StableTime client configuration through
REMOTE_VIEW_STABLE_TIME_CONFIG. Run python3 scripts/sanitizer/qualify.py.
The harness prints synthetic timings in milliseconds and stops on failure.
It checks three serial workflows in each mode before running two sessions
with two workflows each per mode. Measurements include command startup and
the intervening clock queries. The disabled comparison measures the trusted
ordinary callback on the same page. Verify service-free operation separately
with the development launcher and the Sanitizer socket unset.
