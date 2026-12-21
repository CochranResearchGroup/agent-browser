# P316 Reusable automation families

Status: IN_PROGRESS

Product lane: PL-RECIPES

Owner: ecochran76

[Spec 945](https://github.com/CochranResearchGroup/agent-browser/issues/945)
and ADRs 0008 through 0013 govern the application workflow. The integration
branch is recipes/spec945 from 829ed9ee7. Use the native issue dependencies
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

## Remaining acceptance

Twelve of 22 child issues have closed. Reconcile the original pending open
before further profile work. Verify all four mappings and browser pins for
946. Confirm the intended account and workspace before the single standard
turn for 952. Resource discovery for 955 still needs a separately authorized
live GPT invocation. For 961, restore application access and verify the
design in its workspace. Follow native dependencies for 947, 953, 954, 957,
962 and 967. Keep the user installation and live evidence separate from
development fixtures.
