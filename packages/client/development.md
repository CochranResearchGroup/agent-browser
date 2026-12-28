# Local Continue development

Use Linux, Node 24 with native TypeScript support, and an already reviewed 0.28.0
development generation. This entry is internal to the checkout. It never installs
an application or changes the global launcher.

From the repository root, set M1_BINARY to the absolute canonical path of the
generation's native agent-browser executable and M1_DIGEST to its full SHA-256
from the trusted development installation receipt. Set
AGENT_BROWSER_SMOKE_BROWSER_EXECUTABLE to an absolute Chrome executable.
Use a short, private TMPDIR for disposable homes and Unix sockets.

Run these checks from the root.

    pnpm --dir packages/dashboard exec tsc --noEmit --strict --skipLibCheck --module nodenext --target es2022 --types node --allowImportingTsExtensions ../client/development.ts
    node --test packages/client/development.test.mjs
    node packages/client/continue.smoke.mjs

The smoke uses a local data URL. It opens a task through the application, reads
the briefing and continues the original target through both the application and
the native generation. It disconnects a client during an operation, checks the
owner's original record and verifies one effect on the page. It then stops the
fixture Chrome and verifies Continue's recovery advice on the retained task.

Reconnect status can verify the original browser process and target. To decide
what to do about an earlier action, look up the original operation using
`browser_command` with action `task_operation`, the same `taskId` and the
original `params.requestId`. Browser-wide pending counts cannot establish an
individual operation's outcome. Do not replay an uncertain action.

The smoke compares the same retained task and operation through a direct native
connection to verify rollback. It runs against the pinned generation without a
candidate build or runtime installation.

The entry expects the caller to supply an isolated development environment,
including a disposable HOME, application home and socket directory. The
development marker alone does not isolate any state. Use the smoke above for
the complete environment. Never point this entry at a shared session.
