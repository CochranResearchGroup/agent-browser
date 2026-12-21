# Share authentication contracts across runtimes

Agent Browser serves multiple applications. ASBA SDK enables independent
browser services embedded in individual applications. Neither service needs
the other running to coordinate its own workflows.

Where behavior genuinely overlaps, use language-neutral contracts, native
implementations and shared conformance tests. Reuse Python components where
appropriate. Sharing a contract does not transfer ownership of a journey
or require a common runtime or release schedule.

## Operations and continuity

Expose request, progress inspection, resume, cancellation and application
verification as supported Agent Browser operations. Retain non-secret journey
state across process and agent changes. Reconcile ownership and unresolved
actions before continuing. Verify each transition through redirects, owned
popups, federated providers and application returns. Check the destination
identity independently.

## Registration and qualification

Register methods independently with their permissions, dependencies, readiness,
qualification status and actionable diagnostics. Keep sensitive material with
its owning service. Persist evidence, limitations and the last successful
verification by application, provider, method, browser environment and account
or tenant applicability. Private account details belong in governed local state.

Use Scrapaper for institutional Microsoft sign-in, gcloud-mcp for Google
authorization and Canva for website sign-in through Google. Preserve working
integrations until replacements demonstrate equivalent outcomes. Onboard each
provider and application through discovery, implementation, testing,
qualification, documentation and maintenance. Teach recordings remain optional.

## Provider extensions

Model identity providers independently of authentication methods. Browser
sign-in and API authorization share lifecycle, progress, diagnostics, recovery
and qualification concepts. Each requires its own authority and evidence.
A working browser session cannot establish an API grant.

Give providers a stable extension contract so ordinary additions require no
core change. Each implementation declares supported contexts, recognizable
states, transitions, dependencies, completion evidence, recovery, cancellation
and qualification coverage. Version and qualify providers independently.
Maintain compatibility information, tests and documentation per provider.

Keep tenant-specific requirements in application extensions to the reusable
provider. Integrate methods through existing owning services. Agent Browser
does not maintain a second credential store.

## Synthetic integration tests

Build a reusable local test application with fictional identities and
simulated providers. Exercise redirects, popups, account selection, delays,
interruption and workspace verification without production profiles or
real accounts. Preserve the distinction between conformance and live evidence.
