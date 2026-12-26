# Sanitizer outage recovery

When the selected tab requires Sanitizer and the shared listener stops
responding, the shield shows **Outage blocked** and **Disconnected**. Agent
observations are withheld. The last protected delivery remains visible as
history, and the editor and preview links disappear until the connection
returns. The tab and its existing authentication can remain open.

**Optional edits off** and **Processor passthrough authorized** describe
policy decisions made by a responsive Sanitizer service. A processor can
also be blocked while that service stays connected. The shared listener
must respond before protected automation can use any processor policy.

Once Sanitizer responds again, take a fresh observation on the same tab.
Previous element references expire when the connection is lost or replaced.
An interrupted interaction might already have changed the page. Use a fresh
observation to inspect its effects before deciding whether to act again.

To resume ordinary automation while offline, turn off the master switch in
Protection settings, ask trusted Codex to “Turn off the Sanitizer master
switch,” or run `agent-browser sanitizer settings master off --operator`
through the trusted owner CLI connection. The Codex and CLI paths need a
supervisor that supplies that connection. An ordinary terminal has none, and
no installed launcher provides it yet. After recovery, turn the master
switch on to restore the saved configuration and take a fresh observation.

## Fixture validation

`test_outage.py` uses a retained disposable Chrome page and a real
Sanitizer redemption listener. It exercises both stale socket files and
listeners that accept connections without responding. The fixture checks
withholding, the effect count of an interrupted click, fresh references,
protected delivery after reconnection, and emergency disablement through
the owner CLI and trusted Codex. Run it with the shared Sanitizer test
dependencies and set `P318_CLI` and `P319_CLI` to the reviewed local CLI.
The dashboard shield fixtures cover the operator-facing status and links.
