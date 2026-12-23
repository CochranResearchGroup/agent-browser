# P316 Reusable automation families

Status: IN_PROGRESS

Product lane: PL-RECIPES

Owner: ecochran76

[Spec 945](https://github.com/CochranResearchGroup/agent-browser/issues/945)
and ADRs 0008 through 0013 govern the application workflow. The original integration
branch was recipes/spec945 from 829ed9ee7. Use the native issue dependencies
for scheduling. Leave the parked provider offline. Keep identities, private
preferences and runtime receipts outside the repository.

## Delivery and acceptance

- 946 and 947 qualify the intended browser profiles and prove shared task
  isolation. Confirm live workspace and browser identity separately from
  registry metadata. Preserve ambiguous imports.
- 948 inventories procedures and gaps. 949 through 951 discover a capability,
  resolve identity and choose a method. The integration owner coordinates
  shared documentation, skill routing and catalog changes before consumers.
- 952 through 957 cover independently observed ChatGPT workflows, interrupted
  operations and concurrency. Preserve peer tabs and unresolved operations.
- 958 through 960 cover onboarding, readiness and corrections. Teach is optional.
- 961 and 962 repeat onboarding and verify the intended Canva artifact.
- 963 through 965 expose coverage and maintenance. 966 tests a portable
  installation without carrying credentials or readiness across machines.
- 967 requires fresh agents and installed evidence, including the actual
  outcomes and resource baseline. Report missing prerequisites separately.
  Source fixtures cannot establish live acceptance.

## Receipts

PR 968 closed 948. Four inventory tests, eleven policy checks and changed-link
checks passed on 43a9b2895. The documentation build passed on the same site
inputs. The historical inventory grants no provider execution authority.

PR 969 closed 949 after nine tests passed from source and an isolated skill
installation. PR 970 closed 950, 951 and 958 on the same integration history.
At dd71e6238 all 26 source and development installation tests passed, along
with policy wiring, changed links, handoff documentation and the docs build.
The worked example matched the archived design in a synthetic workspace
without Teach. Real application observations remain separate acceptance gates.

PR 971 closed 959 and 966. At 5d11d66ec all 40 source and isolated installation
tests passed with matching skill digests. Policy wiring, changed links and
handoff documentation passed. The portable fixture required local binding
and independent qualification. Canva duplicate-title and readback tests
are synthetic. Issue 961 still requires a verified design in its workspace.

PR 972 closed 960 and 964. At f3966c51e all 52 source and development
installation tests passed, including conflict handling, rollback, passive
maintenance and schedule revision checks. The docs build, policy wiring,
changed links and handoff docs passed. No recurring schedule was activated.

PR 973 closed 963. At ddcf10ebc the dashboard and docs builds, mounted
Chromium test, inspector checks, policy wiring, links and 52 source and
52 development installation tests passed. The preference test used a
simulated picker with a real temporary file, then verified reload and CLI
agreement. Production dashboard installation remains separate.

PR 974 closed 956. At 712d8e927 all 59 tests passed in source and an isolated
installation with matching digests. Policy wiring, links, handoff docs and
the docs build passed. The observed Settings view covers only General.
The live conversation check for 952 remains outstanding.

PR 975 closed 965. At 271895ee3 the mounted dashboard test traced grouped
failures and checked revision changes and restore against the skill CLI.
Dashboard and docs builds, inspector checks, policy wiring, changed links,
handoff docs and both 59-test skill runs passed.

PR 976 delivered the resource discovery fixture. At f52133bed the docs build,
policy wiring, links, handoff checks and both 63-test runs passed. Shared skill
publication at 8cb24d828 passed all 63 tests again in the installed directory.

Issue 952 closed after a fresh agent used the published skill and local
catalog to find the standard conversation guide. The agent verified the
active account, workspace and default model, reconciled a navigation timeout
without replay and submitted once. A separate read of the same conversation
matched the original turn and complete reply. The UI showed the selected
model but no separate execution label. Keep account and turn details private.

## Remaining acceptance

The integration continuation uses recipes/spec9451 from 8cb24d828.
All four browser owners report the intended executable pin and matching
running build. One signed-out profile still blocks 946 and shared-profile
acceptance. Keep the alternate import unchanged. The workspace resource
check for 955 still needs live listing and invocation. Resolve the original
tab request before any new attempt. Canva sign-in blocks 961. Preserve
the existing handoffs and consult native dependencies for the remaining
scenarios. A synthetic transfer cannot close 954.
