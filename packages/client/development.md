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
the native generation. It then stops the fixture Chrome and verifies that
Continue advises checking reconnect status for the same task. Continue requires
fresh evidence of the original browser process and target before resuming.
Uncertain operations remain pending and must never be replayed. To exercise
rollback, the smoke opens a direct connection to the same native generation and
reads the retained task before closing it. Rerun the smoke after an edit.
No candidate build or runtime installation is involved.

The entry expects the caller to supply an isolated development environment,
including a disposable HOME, application home and socket directory. The
development marker alone does not isolate any state. Use the smoke above for
the complete environment. Never point this entry at a shared session.
