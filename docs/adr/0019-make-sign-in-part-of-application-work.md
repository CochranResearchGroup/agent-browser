# Make sign-in part of application work

A user requesting work in an application should not need to prescribe each
sign-in step. When an access check finds a signed-out state, start the
authorized journey automatically. Use the established method for that
application and identity. Revalidate current applicability before using
privacy-safe history of successful methods, observed states and integrations.

Diagnose dependencies, integration availability, stale state and unfamiliar
screens through supported recovery first. Keep routine progress quiet.
Communicate meaningful delays, required human actions and unresolved failures.
Honor any required disclosures.

## Acceptance

For qualified workflows require zero unnecessary prompts, duplicate attempts
or unintended account or workspace changes. Recognize existing access,
continue automatically after required participation and provide actionable
reports for unresolved failures.

Qualify complete workflows in order, starting with Canva through Google,
then institutional Microsoft sign-in using the ISU reference, then Google
CLI authorization using gcloud-mcp. Apply the installed workflow checks in
ADR 0013. This order establishes priorities and grants no live effects.

## Canva acceptance benchmark

Use the earlier high-friction Canva journey as the regression baseline. On
each of the three agent seats, have a fresh agent use installed discovery
without authentication coaching. Give it an ordinary request to open an
accessible test design and verify its workspace. Require an authorized read
of the actual design and independent evidence of the intended account and
workspace. Keep the application task read-only. Exclude edits and exports.

Cover existing Canva access, Google already signed in while Canva is signed
out, account selection, additional verification, the wrong workspace, provider
unavailability and interruption. Exercise hostname mismatch separately.
Require useful diagnosis and supported identity resolution with origin
verification preserved. Use controlled fixtures where live reproduction
would be unsafe. Distinguish fixture results from live evidence.

Compare interventions, delay and completion against available baseline
evidence. Record missing measurements and seat-specific gaps explicitly.
Turn reproducible failures into synthetic regression tests and guidance,
retaining privacy-safe evidence of the failure and resolution.

## Delivery sequence

Track this as a dedicated PL-AUTH roadmap initiative with independently
closeable tickets. Each milestone needs a demonstrable workflow improvement
and explicit acceptance evidence.

1. Establish contracts and a coordinator that can resume an existing request.
2. Register an independently versioned provider and diagnose an incompatible
   installation through the CLI and MCP.
3. Exercise the shared conformance suite against a local synthetic application.
4. Qualify Google sign-in against the read-only Canva benchmark.
5. Qualify Microsoft institutional sign-in against the ISU reference.
6. Verify Google CLI authorization independently and qualify remaining service
   integrations individually.
7. Demonstrate peer survival, restart recovery and independent three-seat use.
8. Publish compatible skills and verify discovery from fresh installed clients.

Reconcile existing issues #357, #546, #596, #667 and #669 before creating
overlapping work. Coordinate Canva evidence with P316 issue #961. Browser
authentication covers only part of that application's onboarding.
