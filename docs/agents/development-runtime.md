# Isolated development runtime

- Publish user-scope skills only from pushed `origin/main` through `skill-publishing`. Feature branches and worktrees never install user-scope skills.

- Use `agent-browser-dev` and the `development-runtime:*` package scripts for
  experimental installed validation. Keep experimental binaries out of
  production.
- Development runtime JSON status reports configured listener numbers under
  `ports`; service process identities remain under `units.*.mainPid`. Doctor
  prints the configured port while separately checking listener ownership.
- Build ordinary installed candidates with
  `pnpm build:development-candidate`. It uses the optimized Cargo `ci` profile
  at `cli/target/ci/agent-browser`. Reserve `pnpm build:native` and its full
  release profile for the final production or release gate.
- The development publisher pins a Linux-compatible browser executable. Set
  `AGENT_BROWSER_DEV_BROWSER_EXECUTABLE` only to an absolute reviewed
  executable before installation.
- Run `pnpm smoke:development-browser-launch` after development publication.
  It performs three disposable open, URL-read, close, and residue checks while
  preserving production identity.
- Development service GC requires positive development-environment ownership.
  A process that is merely absent from development Service State is foreign or
  unknown, not a cleanup candidate.
- Use `pnpm development-runtime:skill-sync` to publish repository guidance into
  the development pseudo-home. Leave the shared user-scoped skill unchanged
  when validating experimental behavior.
- The development presentation provider is optional for dashboard-only work.
  Provider-backed acceptance must set
  `AGENT_BROWSER_DEV_PRESENTATION_PROVIDER_REQUIRED=1` and pass the exact
  development provider doctor without borrowing production resources.
- Before staging the development provider, set
  `AGENT_BROWSER_DEV_PUBLIC_OPERATOR_URL` to its reviewed public HTTPS origin
  and `AGENT_BROWSER_DEV_EXTERNAL_INGRESS_REVISION` to the immutable reviewed
  Cooper deployment revision or receipt ID. They are required together and
  are bound by a deterministic digest. Read-only status and doctor commands
  reuse a validated binding from an installed v2 provider manifest when both
  variables are absent. Initial staging and provider mutation still require
  the explicit pair; partial or changed explicit values fail closed. Loopback
  is a local diagnostic only.
- Before provider mutation, run `pnpm development-runtime:provider-plan`,
  `pnpm development-runtime:provider-stage`, and
  `pnpm development-runtime:provider-preflight`. Apply only with
  `pnpm development-runtime:provider-apply -- --apply --defer-ingress`, then
  publish Cooper ingress after the provider-ready checkpoint.
- Provider doctor success does not prove Service capacity projection. Require
  non-null `presentationCapacity` from development Service Status before
  running presentation-capacity acceptance.
- Plan 0158 external-vantage evidence runs only through the manually dispatched
  `p158-external-vantage.yml` workflow. Its protected GitHub environment must
  supply the durable handoff, dashboard credentials, expected retained
  identity, prepared synthetic pixel-marker region, and synthetic-only visual
  capture attestation as secrets. Keep this lane on manual dispatch only.
  Dispatch calibration with one shared RFC3339 start at least 30 minutes in
  the future; both clients bind to its hashed 20-minute schedule and end.
  The two client jobs must finish successfully before accepting the aggregate
  receipt; partial artifacts are diagnostic evidence only.
- Use `pnpm development-runtime:provider-scale-out -- --apply` and
  `pnpm development-runtime:provider-scale-in -- --apply` for one-route elastic
  lifecycle effects. Scale-out is pressure-admitted. Scale-in requires elapsed
  cooldown and an exact reference-free route. Scale-out must defer unless the
  installed helper already proves exact, idempotent route-session reclamation.
  A quarantined result is a failed
  operation with a retained cleanup obligation, not permission for broad
  process cleanup.
