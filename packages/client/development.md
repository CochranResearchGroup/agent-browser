# Local Continue development

Use Linux, Node 24 with native TypeScript support, and an already reviewed 0.28.0
development generation. This entry is internal to the checkout. It never installs
an application or changes the global launcher.

From the repository root, set M1_BINARY to the absolute canonical path of the
generation's native agent-browser executable and M1_DIGEST to its full SHA-256
from the trusted development installation receipt. Set
AGENT_BROWSER_SMOKE_BROWSER_EXECUTABLE to an absolute Chrome executable.
Use a short, private TMPDIR for disposable homes and Unix sockets. The smoke
uses the configured StableTime client from the calling environment so a
disposable browser home does not hide its clock configuration.

Run these checks from the root.

    pnpm --dir packages/dashboard exec tsc --noEmit --strict --skipLibCheck --module nodenext --target es2022 --types node --allowImportingTsExtensions ../client/development.ts
    node --test packages/client/development.test.mjs
    node packages/client/continue.smoke.mjs

The smoke opens equivalent tasks on a local data URL through the application and
the native generation, compares fresh observations, and verifies that each task
has an independent browser and target. It disconnects the application caller
during an operation and issues Continue while the original operation is still
pending. It reads the operation independently by its original request ID and
verifies one effect on the page. After stopping the application's fixture
Chrome, it verifies that reconnect status still returns retained task metadata
while Continue requires intervention. It also checks the independent native
task's fresh observation and recovery after stopping its Chrome.

Use `browser_reconnect` with operation `status` to inspect retained metadata.
Require fresh evidence of the original browser process and target before
resuming browser work. On an ordinary task, `browser_continue` with
`status: observed` and `urlObserved: true` reports a fresh observation of that
task's target. To decide what to do about an earlier action, look up the original
operation using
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
