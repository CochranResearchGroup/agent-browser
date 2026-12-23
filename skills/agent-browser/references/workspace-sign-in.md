# Workspace sign-in

The ordinary workspace reuses existing ingress sign-in without a second password
form. Agent Browser and Remote View require the same Authelia guard. Native dashboard password login and previously signed local cookies are disabled until compatible interoperation exists. Missing verifier configuration or an unavailable owner denies access. Authelia admission grants workspace operator access without local dashboard accounts or roles. Website account authentication is separate.

Configure the verifier and workspace URLs in the backend's reviewed environment:

- `AGENT_BROWSER_DASHBOARD_INGRESS_VERIFY_URL`: trusted Authelia owner URL with
  exact path `/api/authz/forward-auth`; HTTPS or numeric-loopback HTTP only.
- `AGENT_BROWSER_DASHBOARD_INGRESS_WORKSPACE_URL`: fixed public HTTPS workspace
  GET/ACL target. Review owner ACL and verifier peer-IP semantics. Caller Host
  and forwarded headers cannot select it.

The obsolete `AGENT_BROWSER_DASHBOARD_INGRESS_USERS` setting is ignored. Actor
attribution retains the exact verified Authelia principal.

Only a direct owner HTTP200 with one valid Remote-User
establishes identity. The backend sends the session cookie and creates
ForwardAuth metadata from the reviewed URL. Arbitrary caller Remote-* headers
never authenticate. Redirects are not followed or exposed as navigation targets.
Owner302/303/401 requires sign-in; owner-denied identities return403;
malformed/unavailable owner verification returns503. Partial/invalid config
fails closed. Recovery retains the selected browser URL and distinguishes
sign-in, denial, redirected content and service failure.

Missing owner configuration denies access. Existing auth-directory/auth-file
overrides remain supported for the private request-proof store. Native
password login returns `native_auth_disabled`; signed native cookies never
authenticate or renew. Authentication source is ingress. Authelia owns the shared
sign-in and sign-out for Agent Browser and Remote View.

Never read credentials into logs, tracked docs or command arguments. Configure
or mutate installed ingress only within its explicit authority. Source fixtures
prove neither installed cookie delivery nor actual Native workflow acceptance.

## Manual workspace tools

Use the compact top-toolbar Open browser tool for Chrome/Chromium, exact installed build, existing/new durable/disposable profile, CDP-free or connected mode, and optional HTTP/HTTPS/blank URL. Disposable plus CDP-free is the default. Manual tabs follow the configured inactivity lifetime, including while the dashboard is closed. Select **Keep open after inactivity** to retain the task until explicit closure. Compatible connected sharing creates an independent task/tab; CDP-free has one owned window. Return to that task or choose another profile. Use Profile Lab for independent copies. Changing an original closed profile build requires explicit migration/sign-in risk confirmation.

A lost launch reply retains the original operation. Inspect it without creation replay. Only a confirmed refusal with no effects permits revised choices. A ready allocation selects exact browser/task/tab IDs; Native visibility remains independently qualified by the existing Remote View consumer. Remote View retains input, recording and narration controls.

Profiles and SiteGuides stores multiple intended site/account/organization associations. Intended labels, observed identity and authentication freshness remain distinct. Explicit profile choice is honored. Automatic routing needs a unique compatible exact intended identity; ambiguity/conflict requires a choice. Public policy filters profile read/use/write, and association edits preserve authentication evidence.

## Teaching from the workspace

Choose **Teach this site** in the compact toolbar after selecting a managed
browser task, or open the **SiteGuides** library tab. Select a configured site
and explicitly choose the intended account and organization/workspace, or mark
account unknown and personal/no organization. These
labels do not prove the signed-in identity. Use the existing Native Remote View
recording and human-narration controls, then select finalized evidence. The
workspace consumes those recordings; it does not add a viewer or recorder.

Recording choices currently require server-configured, scoped references in the
private SiteGuides configuration. Automatic discovery from the Remote View
producer is not available. Never paste recording bearer credentials into the
workspace. Missing source, Speech or receiving-verifier configuration is an
explicit prerequisite, not permission to substitute synthetic evidence.

The installed teaching support uses Node 18 or later and ffmpeg to consume
bounded visual samples from authorized finalized video. The configured chat
gateway receives those images and all selected human transcript segments. Its
teaching request has no browser tools and can only produce an inert draft.
Missing gateway configuration leaves interpretation unavailable. The first
useful draft precedes focused questions. Review exact content, retain its
confirmation receipt, and run a distinct fresh repeat through the existing
receiving verifier before accepting an immutable revision. Failed candidates
preserve the previous accepted guide. Unknown operations retain their original
references and must be inspected before another submission.

Installed/source-free checks and synthetic fixtures establish implementation
behavior. Real narrated teaching and authenticated profile-copy experiments
remain separate acceptance work.

### Private SiteGuides support configuration

Set `AGENT_BROWSER_SITEGUIDES_CONFIG` on the backend to an absolute, owner-owned,
non-symlink JSON file with mode0600. Its `schemaVersion` is
`agent-browser.workspace-siteguides-host.v1`; `candidateDirectory` identifies
the existing private candidate store. Optional `sources` maps descriptive keys
to existing scoped Remote View recording-reader selections, URLs and private
`tokenFile` references. Each selection binds the original task, finalized
recording and selected narration. Optional `speech` configures the existing
Speech adapter and its private token file. `freshRepeatReceipts` resolves exact
receiving-verifier references to its immutable private receipts. These are
server-owned settings; callers cannot supply paths, actor authority or tokens.

Use the existing recording-access and Speech owner contracts when provisioning
those bindings. An empty configuration does not make recordings or verification
available. The `AI_GATEWAY_URL`, `AI_GATEWAY_API_KEY` and `AI_GATEWAY_MODEL`
settings are shared with existing chat configuration; teaching uses a separate
inert request with no browser tools. Keep configuration, tokens, transcripts,
recordings and actual account evidence outside the source repository.
