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
