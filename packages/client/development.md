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

    pnpm --dir packages/dashboard exec tsc --noEmit --strict --skipLibCheck --module nodenext --target es2022 --types node ../client/development.ts
    node --test packages/client/development.test.mjs
    node packages/client/continue.smoke.mjs

The smoke uses a local data URL. It opens a task through the application, reads
the briefing, continues the original target, then reconnects directly through
the same native generation and checks identity before closing the test task.
This also exercises rollback. Rerun the smoke after an edit. No candidate build
or runtime installation is involved.

The entry expects the caller to supply an isolated development environment,
including a disposable HOME, application home and socket directory. The
development marker alone does not isolate any state. Use the smoke above for
the complete environment. Never point this entry at a shared session.
