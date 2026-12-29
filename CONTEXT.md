# Agent Browser

Agent Browser coordinates browser automation and operator-visible remote control while separating access authority, work coordination, and exact runtime lifecycle ownership.

## Language

**Development lane**: One independently mergeable development intent with a work item, product lane, branch, and terminal disposition. It is distinct from a runtime lane.

**Checkout custody**: The live Git state of a development checkout, including registered worktrees, dirty state, local and remote refs, and open pull requests. A paused branch without a checkout remains a ref.

**Work-item intent**: The declared development intent on a GitHub Issue, including objective, owner, product lane, and branch. It does not prove checkout custody.

**Agent observation**: Information about a browser or page delivered to an agent, including screenshots, snapshots and results derived from the document object model (DOM).

**Sanitizer availability**: An agent can discover its effective protection policy and request a change through its usual browser tools without special setup. Availability alone says nothing about whether a particular observation was protected.

**Protected browser session**: A session in which agents receive only **agent observations** approved for delivery by Sanitizer. An authenticated human may still see the original desktop.

**Sanitizer integration**: The operator's choice to route Agent Browser observations through Sanitizer. Disabling the integration restores ordinary browser automation.

**Sanitizer delegation**: An explicit instruction from the authorized operator, including through Codex, allowing an agent to perform a specified Sanitizer action on the operator's behalf. A configuration instruction alone grants no access to private previews.

**Temporary Sanitizer override**: A revocable change limited to the authorized scope and lifetime. A task exception ends on completion, cancellation or the authorized deadline, whichever comes first.

**Timed global disablement**: An operator-directed suspension of Sanitizer across all Agent Browser agents, profiles and jobs for a specified interval. It leaves unrelated ASBA activity untouched.

**Original access grant**: Explicit permission to inspect specified unredacted content for a particular task. It covers the named agent unless the operator explicitly includes the verified task team.

**Linked rule set**: A set of Sanitizer rules shared by multiple profiles. Activated edits apply to every linked profile. An independent copy follows its own edits.

**Sanitizer master switch**: The authorized human operator's control over integration across Agent Browser. Off takes precedence over every profile. On restores the saved global default and profile overrides.

**Sanitizer global default**: The integration setting inherited by profiles without an explicit override while the master switch is on.

**Sanitizer protection**: The owner's policy for processing observations while the **Sanitizer integration** is enabled. Turning off optional transformations leaves mandatory protections in force.

**Sanitizer shield**: The persistent dashboard entry to Sanitizer management. Its contextual counterpart in Remote View opens the same controls for the active browser, application and page.

**Sanitizer profile identity**: The enduring identity of a browser profile for rule assignment. Renaming the profile preserves it. A replacement profile with the same name has a distinct identity.

**Sanitizer profile rule**: A rule that applies to observations associated with a particular browser profile. It supplements application rules by default. A **Sanitizer profile override** determines whether integration is enabled.

**Retained observation**: Browser information kept for later access, including a screenshot, download, diagnostic record or job result. Each later delivery to an agent is a new observation.

**Sanitizer profile override**: An operator setting for a browser profile that selects Inherit, Always enabled or Always disabled. The configured choice and effective runtime state are shown separately.

**Task operation capacity**: Runtime-configured active history capacity, distinct from lifetime operation count. Acknowledged completed records move to durable original-operation custody before extension; pending and uncertain records remain active. Archived originals retain lookup, duplicate protection and Native attempt/episode evidence.

**Operation retry window**: The documented period during which a caller can resubmit an original browser operation and recover its recorded outcome. After expiry, a late replay cannot execute the action again. A fresh operator instruction can initiate a new operation.

**Retention and popup admission**: Live operational policy bounds unreleased retained claims and new eligible popup admissions. Released original claims remain discoverable without consuming admission. Popup overflow defers targets while the original task continues; increasing policy does not replay input or expand access.

**Inactivity observation**: The owner starts an inactivity window at its first StableTime observation of the current activity record. It preserves that observation across restart. Successful activity renews the addressed tab and session. The first observation gives legacy records a fresh window, and automatic closure starts only after the configured interval has elapsed within StableTime bounds.

**Reconnect and runtime lane capacity**: Live reconnect admission preserves all original request receipts. Runtime lane admission uses system defaults before construction; task overrides never enlarge the host budget. Lowering policy does not evict retained lanes, discard constructed owners or rewrite a completed original. Manifest capacity is a startup snapshot.

**Teaching capacity**: Live admission limits for append-only lineage revisions and retained working contexts/catalog entries. Existing owners inspect/update policy without truncating original history, duplicate detection or task permissions.

**Recovery attempt**: One occurrence-bound inspection, supported remedy and verification cycle with a stable attempt ID. Live policy limits attempts and checks without progress; extension preserves originals. Interrupted attempts reconcile verification without remedy replay. A verified owner acknowledgement can support a caller-attributed resume report, separately from website success or task completion.

**Owner-refused no-effect original**: A terminal failed operation whose immutable owner seal proves input was not dispatched. Historical settlement remains valid across later browser epochs; a new input intent still requires current observation and authority. Unknown effects cannot enter this state.

**Refusal occurrence**: One sanitized public failure linked to private journal custody. Its occurrence ID survives workflow adapters; logging delivery, operation effect certainty and successful recovery are separate observations. Supported task-scoped failure-log reads do not dispatch browser input.

**Workspace launch acknowledgement**: The original operator-bound launch intent
and owner response for one immutable operation. Stable ingress must allow the
bounded launch response to arrive; an ingress timeout never proves a launch was
refused or grants replay. Profile publication, Native visibility and successful
CDP mode conversion require separate evidence.

**Browser popup default**: New Chromium launches preserve normal blocking of
unsolicited popups. User-activation clicks can open legitimate popup workflows;
explicit custom launch arguments remain a separate opt-out. Retained browsers
keep their original launch posture.

**Managed executable default**: The browser owner resolves its startup executable
from explicit environment/configuration and the chromiumQ artifact manifest.
This is independent of a service access-plan recommendation. A required missing
chromiumQ default cannot authorize generic testing-Chrome discovery; existing
profile selection and running-browser custody remain separate.

**Missing selected browser**: A disappeared executable pin is a local launch
precondition failure, detected before new launch custody. Build inspection offers
explicit installed replacements through the existing owner recovery route,
including current manifest-backed ChromiumQ. Profile data and retained tasks
remain owned by their original stores; selecting a replacement neither settles
unknown website input nor proves authentication or Native viewer readiness.

**Mode restart persistence failure**: Named-profile publication acquires SQLite
write intent before reading and comparing the catalog. A deferred read transaction
could fail its write upgrade with SQLITE_BUSY even with the configured busy timeout,
leaving a mode operation at `launch_dispatched` after its original browser exits.
Stale-catalog edits still fail comparison; lock admission is separate from runtime
recovery. Exact-profile absence and same-operation reconciliation remain separate
from permission to launch again.

**Mode replacement handoff lineage**: A continuous chain of completed owner
operations joins the frozen invitation target to the current published process.
Intermediate replacement identities must exactly join the next original, with
logical scope, debugging posture and positive original absence preserved at each
edge. Missing or ambiguous history is refused. Rejoining keeps the invitation's
control epoch and human/passive state, independently of idle-retirement mapping,
and grants no Native input ownership.

**Live handoff continuity**: A durable Native handoff presents the exact live original browser independently of a pending mode conversion. Presentation does not advance or cancel conversion, erase its journal, or permit a replacement launch.

**View Only** is a setting for one Remote View viewer. The eye lets the human switch that viewer between observing and sending input. Other viewers and the desktop’s automation input setting are independent.

**Automation input** is input an agent sends to a desktop instance. The green arrow shows whether that desktop accepts it. The human can change the setting directly or instruct an agent to change it on their behalf. An interactive human viewer and enabled automation input can coexist.

**Shared workspace authentication**: Authelia authenticates Agent Browser and Remote View. Native dashboard passwords and cookies remain disabled until compatible interoperation exists; Authelia admission grants workspace operator access without local dashboard enrollment or roles. An Agent Browser identity never proves a separate dependency session.

**Dashboard build readiness**: Installation requires embedded frontend assets, not only a responding HTTP listener and matching executable digest. The one-file Rust fallback is useful for source compilation but cannot qualify a workstation candidate. Dashboard presence is separate from authenticated viewer and browser workflow acceptance.

**Retained manual-browser recovery**: A valid handoff can wake the same logical
CDP-free task after positive original-process absence, through settled automatic
retirement or qualified ordinary exit. Existing Native launch admission still
applies. CDP-free startup suppresses Chrome first-run and default-browser prompts.
Mode qualification uses the exact observed unpublished replacement assignment
before publication, while logical task and kernel-process checks remain binding.
Window qualification observes only; input-policy readiness does not gate lifecycle completion.
Peer observations do not publish an unqualified replacement or invalidate its
exact process/window readiness. Durable launch custody survives owner refresh.
Owner publication permits desktop movement only with exact valid pending assignment custody.
An observed launch without an admitted logical state change stays in its durable
journal. A new operation may reset that temporary observation before adopting a
peer snapshot; this neither publishes the replacement nor replays its launch.
Both CDP-backed and CDP-free recovery request Chrome's saved session in the same profile; a new
browser uses its initial startup URL. Logical links survive, but saved pages do
not reconstruct unsaved in-memory state or prove an authenticated account.

**Ordinary-exit handoff recovery**: A retained CDP-backed task restores its profile
and last recorded tab URL after conclusive original process absence. Its
replacement publication records the exact per-tab physical mapping alongside
launch custody, independently of idle retirement. The existing human invitation
retains its epoch and paused reads. Missing historical mappings are not invented;
fresh reconstruction has its own contemporaneous operation and target identity.

**Closed-task handoff**: Link validity and target lifecycle are separate. A valid
closed-task URL offers explicit reopening on that same link. The owner freezes
its reconstruction request and profile choice before effects. Missing saved
profile data requires a disclosed choice before a fresh disposable profile;
reopening does not reconstruct unsaved page state. A new exact-target human
invitation precedes native viewing, and retry retains the same operation.

**Live handoff retention**: An explicit human handoff supersedes automatic close
only after excluding its worker and verifying the immutable original still lives.
The original close attempt and unresolved physical outcome remain recorded.
Unchanged task publication and Native reservation completion restore access;
neither asserts that the browser exited or the close was never dispatched.

**Addressed handoff operation**: Focus and live handoff initialization reconcile
only activity and Native retirement groups containing the addressed profile.
They retain the complete durable snapshot and all custody records. Own-profile
and shared-group fences remain binding; unrelated provider work stays with its
owner and global maintenance. Foreground and maintenance retain separate runtime adapters over the same durable
owner state. Maintenance provider waits do not hold the foreground request mutex;
publication and lifecycle fences still govern conflicting operations.

**Session publication reconciliation**: Used by task continuation and handoff
consumers before target selection. A three-way merge of a host's loaded
baseline, resident metadata and current durable metadata inside one SQLite
writer transaction. Independent edits survive together. Current resource
identity wins overlapping observations; private append-only receipts retain the
conflicting evidence. Publication does not replay an effect or grant custody.

**Workspace ingress identity**: A session verified directly by the configured
Authelia owner against a fixed reviewed workspace GET/ACL target, retained as the exact owner principal without local account or role mapping.
Caller identity headers establish nothing. Local signed sessions are disabled;
website account identity and Native viewer access remain separate.


**Task operation receipt**: Existing-owner evidence for one original addressed
CDP request, retained before transport. Attempt, owner acknowledgement and site
completion are separate. Concurrent first writes share a completely published
private fingerprint key; missing or damaged keys with original history are never
regenerated. Readback never dispatches; Native/Auth journals retain their own
authority.

**Candidate revision**: An immutable SiteGuide child in the existing directory,
preserving parent, source and operation lineage while accepted versions remain.

**Teaching review receipt**: A receiver-owned, attributable explicit operator
decision bound to task, root and exact file/content digests, reverified on reopen.
It does not establish fresh-repeat execution qualification.

**Evidence availability**: Per-reference owner-bound access, distinct from overall
recording access and retention of the accepted procedure.

**Teach**: An optional dashboard workflow for a person to record and annotate
actions on a website to communicate intent to an agent. A demonstration can
inform a **SiteGuide** without establishing that its procedure works.

**Teaching draft**: Inert source-linked teaching knowledge in an existing
SiteGuide candidate. The agent interprets video/narration into parameters,
routines and a composed playbook before focused questions. Inspection validates
shape and source references, not factual truth, approval or successful execution.

**Teaching evidence**: Exact finalized A/V recording and selected isolated
narration linked to Speech Saved/range receipts. Reopened references must match
current Saved metadata, duration, revision and original selected narration.
Exact browser task IDs retain the4000-character identity bound. Gaps, conversion alignment,
speaker identity and critical-token uncertainty remain explicit; a sequence
annotation does not verify recorder suppression.

**Task briefing**: A read-only exact-ID projection of retained goal attribution,
current logical identity, historical verified progress, local artifact references,
pending assistance/control and original uncertain operations. Its process ID is retained metadata for later physical verification, never live ownership evidence. It never launches,
observes a live page, acknowledges human use or turns missing evidence into success.

**Mode-operation lookup**: Inert lifecycle metadata for the existing task and
profile. Human page-read pauses do not prevent inspection or preparation;
explicit confirmation and exact original-process checks remain with the mode owner.

**Owned browser lifecycle close**: An attributable whole-browser close admitted
only after process custody, peer isolation and lifecycle policy validation. A human
handoff does not veto this operator request. The close retains profile storage,
control epoch and prior uncertainty; it does not assert page observation.
CDP-free browser scope uses original-kernel process termination and positive exit
readback. Ordinary task closure keeps its graceful window-close path.

**Mode conversion readiness**: Exact replacement process, requested debugging
posture and Native window observation. Selective-input permission is independent;
conversion does not inject input to qualify publication. An already-dispatched
conversion rejoins its original owner journal before ordinary handoff recovery.

**Browser mode inspection**: Read-only current original-process debugging posture.
CDP and no-CDP require complete current process evidence joined to immutable
owner identity. Missing, changed or stale evidence is unverified. Executable
name/family, native input readiness, viewer delivery and authentication remain
separate observations; inspection does not acquire or mutate a browser.

**Native current-control inspection**: Private authenticated current mode and
exact target evidence for Remote View input qualification. It retains current
link, provider assignment, original process and Native binding checks, and does
not wait for mode-operation history. Remote View independently owns input epochs,
held-input arbitration and the final generation-to-effect guard.

**Private native password paste**: One approved credential entry into a focused
password field on a CDP-free browser desktop. The agent positions focus and
requests the paste. Auth Receipts holds the credential, and Remote View owns
paste delivery. Form submission and provider sign-in verification are separate
actions. An uncertain paste retains the original attempt for readback.

**Inspection review**: An explicit accepted or rejected judgment about one frozen inspection run, scoped to its original workspace, task, browser, tab and profile. Activity retains bounded identity and evidence-reference metadata. The judgment does not change observation validity, execution authority or readiness.

**Exact task routing**: MCP page commands and authenticated dashboard browser
operations retain task identity and resolve the transport lane separately.
A named dashboard command uses the existing owned session route; an unavailable
owner is reported without falling back to the dashboard backend. The managed host joins the exact ID
to the task name and selected browser profile. Missing or conflicting identity
cannot fall back to another same-name task or a fresh launch.

**App browser attachment**: Borrowing an exactly observed app process, canonical
profile and existing page while Agent Browser supplies task operations. Initial
page census remains app-owned; attachment grants no termination or relocation.
Explicit sharing admits exact app participants to distinct logical tasks without
changing the process owner.

**Cooperative human control**: Durable browser-scoped ownership and epoch shared
by supported dispatch routes. Interactive capability and viewing alone prove no
human activity. Actual Native viewer input pauses until service-time-qualified
quiet; explicit per-viewer takeover holds until that viewer returns to view-only.
Other viewers retain their own claims. Agent input does not renew human activity.
Return requires a successful current-epoch observation of the retained page. Dispatched uncertainty is retained without replay. Unmanaged controllers
must cooperate; attribution is separate from operator authority.

**Routine interlock output**: Bounded status/error projection for scheduled
maintenance. It is distinct from the private latest-pass monitor receipt and
explicit detailed JSON. Logging mode does not change maintenance authority,
failure exits, or cleanup qualification.

**Browserless handoff preparation**: A daemon with no attached browser returns
`prepared=false`, `browserPresent=false` and no candidate. This is a local
observation, not proof that shared-host browsers or uncertain effects are
absent. Preserve retained evidence and inspect the existing preserve-mode
workstation transaction before retrying.

**Native operator-journey receipt**: Historical acceptance of an authenticated Native viewer connection and delivered frame acknowledgement, rejoined by the browser owner to the exact current target. The live browser process must identify as Chrome or Chromium, including ChromiumQ. The private companion receipt binds the selected backend manifest and Native lifecycle/viewing identities without rewriting legacy selection or rollback records. `operatorJourneyReady` accepts it only for that exact selected backend; route readiness and anonymous navigation are insufficient.

**Embedded Native page evidence**: A prepared handoff, a readable viewer document and an authenticated Native display connection are separate observations. An unreadable frame may be an access redirect or a framing restriction; it does not prove expired authentication. A readable non-viewer page is unavailable for embedding without establishing why.

**Native viewer continuity**: Exact task focus and desktop viewer lifetime are
separate. Selecting another current tab in the same browser and desktop retains
the connected viewer document while the owner authorizes and performs focus.
An authoritative failure or a different desktop clears that binding.

**Subsystem health evidence**: Separately scoped inventory availability, runtime diagnostic readiness, Native slot readiness and observed selected-view connection state. Unchecked, stale, timed-out or malformed evidence is unverified. Service reachability and handoff preparation do not prove display delivery.

**Automation family**: The capabilities, eligible identities and procedures for
one logical application across its domains and interfaces.

**Automation family registry**: A directory that connects each **Automation family**
to its capabilities, eligible identities, resources, procedures and execution
methods while preserving the authoritative source for each record.

**Execution method**: A way to achieve an **Application capability** with specific
prerequisites, effects and verification requirements. Methods for similar outcomes
may differ in the product experience they provide.

**Profile family**: A group of browser profiles available for use across
applications. Each **Automation family** can draw on several profile families,
and each **Profile family** can serve several applications.

**Routing identity**: A reusable name for the person or organization on whose
behalf work is requested. Each **Automation family** can associate that name
with a different account, application workspace and browser profile.

**Application workspace**: A context within an application that determines
which resources a signed-in account can access. One account can belong to
several workspaces.

**Application resource**: A named item, such as a project or custom assistant,
identified within an account and **Application workspace**. Different workspaces
can contain items with the same name.

**Application capability**: An outcome a user can request within an
**Automation family**, such as exporting a report.

**Capability catalog**: The set of outcomes an **Automation family** supports
or has identified for development, with the methods and conditions for each.

**Family coverage report**: A retained assessment of **Capability readiness**
across profiles and workflows, including gaps and changes since the previous assessment.

**Capability readiness**: Evidence of whether an **Application capability**
can be used for a particular profile, account, workspace and execution method.

**Capability qualification**: A judgment that a particular **Application capability**
meets its acceptance criteria for the specified identity, workspace and method.
A change in relevant conditions can invalidate that judgment.

**SiteGuide**: Versioned knowledge for recognizing a website's states, locating
controls, interpreting results and verifying an intended outcome. Site knowledge
is separate from the selected account and its credentials.

**Routine**: A reusable executable subtask with declared inputs, expected state,
result and effect semantics.

**Playbook**: A composition of routines to reach a website goal. Software, an
agent, or a combination of both can choose the next routine.

**Automation skill**: Guidance for choosing routines and adapting to unexpected
website states using the same SiteGuide and routine contracts as software.

**Hosted caller identity**: The ordinary attested work/thread requesting an
existing hosted authentication helper operation. It is distinct from the
receiving browser task and requires no Bots roster enrollment.

**Receiving browser binding**: The frozen provider, task, profile, browser and
tab tuple where a hosted authentication request may act. The same request
preserves that binding across interruption and independent readback.

**Current protected-field emptiness**: Trusted current evidence that protected
controls are empty, combined with independently verified clean-login/native
safety. It may release capture after a failed attempt, but never erases input
history, proves authentication, renews expiry or authorizes replay.

**Host memory reserve**: Available memory kept for other work and recovery when
admitting a new browser process. Reusing an existing browser does not allocate a
second process. Pressure handling preserves current work.

**Terminal history projection**: The recent completed session and tab records
kept with active browser state. Bounding this projection does not delete older
durable history or change live tasks and valid handoffs.

**Manual login mode**: A managed Native window with no CDP endpoint, debugging
listener or DOM control. Authorized agents can observe screenshots and send
Native input when the exact process, window and provider are ready. Human
takeover is a separate control-authority choice. The mode owns one logical task
and preserves its durable profile; its URL describes initial intent, not the
current page or verified authentication.

**Mode conversion**: An explicit owner operation that replaces a physical
browser with or without CDP while preserving its logical task, profile and
original handoff. Graceful conversion close uses the Native owner's exact-window
close request with the current agent control epoch, followed by independent
original-process exit confirmation. It reviews affected tasks and consequential close choices;
ordinary open never silently changes a running process's posture. Native fullscreen
mode controls resolve the retained handoff through its owner, review the same
durable conversion and reconnect the original link; Native viewer authentication
does not become a second dashboard login. Transient
page state may be lost, and uncertain website submissions are never replayed.
Source or synthetic qualification does not prove installed Native readiness or
authenticated site state.

**Browser operation lookup**: Read-only discovery of retained owner mode-conversion
or profile-copy operations for an exact task, browser and profile scope. Reload
and selection read the original operation ID and supported actions without
launching, closing or copying. Multiple matching copies require selection;
a conflicting operation returns its original locator. Private profile paths
and credentials stay outside public summaries and client persistence.

**Durable profile**: Browser data retained across tasks. Separate tasks can share its browser through distinct sessions and tabs. Profile retention is separate from process, desktop, session and handoff lifetimes.

**Workspace inventory projection**: The redacted managed-owner inventory with
bounded native window and exact CDP observations used by the default dashboard.
It does not wait for service reconciliation or workstation diagnostic scans and
does not grant automation or viewing authority. An explicitly selected current
task may request authoritative handoff verification while descriptive presence
is unknown; only the successful exact live focus makes its viewer ready.
Existing-tab operator handoff uses the shared browser owner directly without a
legacy HTTP launch lane or scheduler job; signed focus and desktop ordering
still gate the effect.

**Handoff link lifetime**: The configurable period during which a handoff link can be used. New disposable-profile links default to seven days. Durable-profile links default to perpetual validity. Link expiry leaves the open tab and its human input available.

**Tab lifecycle ownership**: Shared responsibility for tracking activity and applying retention to an individual tab, independent of exclusive input control. A targeted Agent Browser read or action adopts that tab when interaction begins, even if its reply is lost; discovery alone leaves unknown tabs untouched and adoption claims neither the profile nor peer tabs.

**Tab lifetime**: The independent, configurable retention of a task's tab.
When its inactivity deadline passes, the tab retires unless current evidence
establishes an active claim protecting that exact target. A pending human
handoff qualifies according to its own retention policy. Tabs belonging to
other clients are evaluated on their own deadlines and claims, including
when they share the same browser and profile. The owner closes its browser
when the last live tab ends.

**Tab retirement scope**: Agent Browser evaluates the tabs it tracks. A target
without an Agent Browser tab record receives no tab-level lifecycle action.

**Stale tab**: A tracked tab whose target has no current live evidence.
Reconciliation records the terminal tab state without claiming a physical
close. Its handoff link retains its own validity.

**Tab activity**: Work addressed to one tab by a person or an agent. Another tab's activity, inventory discovery and background health checks do not renew that tab's inactivity clock.

**Handoff link deletion**: Explicit revocation of a handoff link, separate from its lifetime and its target tab's lifetime. It does not close the target tab or browser.

**Handoff target recreation**: Opening a still-valid link recreates its expired target tab from retained target metadata in an eligible browser, or wakes a browser as needed. This restores target access rather than promising recovery of lost in-memory page state.

**Pending-human retention**: Configured protection for a handed-off tab before confirmed human use. Its duration and pressure policy are independent of link validity; four hours is an example configuration value rather than a fixed timeout. Explicit human handoff production prepares this protection; ordinary agent work and readiness resolution do not consume it. Successful human use requires the native provider to qualify an authenticated connection, a delivered display frame and its matching acknowledgement. The browser owner joins that evidence to the current exact handoff/tab/target before consuming the hold. Readiness and redirects preserve retention; tab inactivity resumes after qualified use.

**Pressure inactivity**: An opt-in threshold on each live tab, independent of ordinary tab lifetime and link validity. Disposable count and byte quotas can retire a browser only when every live target is eligible and current activity authority permits it. Link deletion does not make peer work eligible. Broader host resource governance remains a separate program.


**Disposable profile**: Browser data allocated for temporary work and eligible for configured inactivity cleanup only after required references are released.

**Leave-open close**: Preserves the managed task and its live browser for continuation, including across host restart and idle cleanup. It retains occupied profile custody. Explicit `--leave-open false close` ends the task; a full-shutdown operation overrides the preference.

**Ready spare desktop**: A usable vacant desktop prepared for the next independent browser. Maintain one when capacity permits; wrap-around handles overflow, and configurable cooldown retires excess unused desktops.

**Development publication**:
An isolated generation installation whose activation coordinates the runtime host and dashboard process group. Non-activating publication requires stopped units before changing executable bindings. Host retirement preserves retained browser children and persistent private temporary storage.


**Client subject**:
The stable identity to which access policy grants are assigned, together with an explicit assurance level such as locally self-declared or authenticated.
_Avoid_: Runtime owner, daemon identity, session name

**Connection instance**:
The service-generated identity for one live attachment of a Client Subject, used for command attribution and temporary coordination without becoming durable access authority.
_Avoid_: Client ID, principal, browser session

**Access policy**:
The revisioned rules that authorize a Client Subject to observe, use, coordinate, administer, or reclaim a browser resource.
_Avoid_: Lease, runtime ownership proof, profile identity

**Lease-authority kernel**:
The singular authority for active resource claims, monotonic revisions, fencing tokens, and effect authorization. Historical events, terminal records, and projections describe prior outcomes but never become current authority.
_Avoid_: Access policy, Service State lease, runtime ownership proof

**Shared-local profile**:
A profile whose default policy allows locally trusted Client Subjects to reuse one managed browser and receive attributable tabs without first enrolling a strict identity.
_Avoid_: Unowned profile, public profile, exclusive profile

**Policy revision**:
The monotonic version of one Access Policy against which an admission, denial, or policy edit is evaluated.
_Avoid_: Owner generation, lease generation

**Profile occupancy**:
The current set of client work, tabs, controller leases, and viewer leases that must be considered before a profile can become more restrictive.
_Avoid_: Profile ownership, process ownership

**Drain-and-restrict transition**:
A revision-fenced change that stops new admission, clears incompatible Profile Occupancy, and commits a narrower Access Policy only after the required occupancy reaches zero.
_Avoid_: Immediate revocation, force unlock

**Eviction authority**:
The explicit permission to end another Client Subject's current Profile Occupancy during a Drain-and-restrict Transition.
_Avoid_: Policy edit, lease release, process kill

**Registered idle capability**: A current capability with resolved profile identity and no retained owner, browser or subordinate work. Its observation-only lease row reports `registered_idle` with `acquire_profile` recourse, without requiring a runtime binding that cannot exist yet. Acquisition still proves capability authority and current ownership; the projection creates no claim, binding or browser.

**Runtime ownership proof**:
Internal evidence that binds an exact managed browser or runtime process to its profile, executable, process instance, endpoint, and owner generation before lifecycle effects occur.
_Avoid_: Client identity, access permission, profile lease

**Browser launch custody**:
The durable intent and observed process evidence for one browser launch, bound to
an exact profile and desktop assignment. An unresolved intent blocks another
launch or recovery for that profile while unrelated profiles continue through
their own custody and assignment-generation checks. Native cold-launch path and
capacity preflight precedes durable intent; failure there creates no process
claim. Failure after intent admission still requires exact reconciliation.
The launch observation optionally freezes the original kernel start identity.
Capture is tied to the unreaped launched child or verified profile attachment;
restart reads immutable custody instead of filling missing evidence from a live
PID. Missing legacy evidence stays missing. Its first durable observation
atomically promotes the database reader version. Retirement use of this evidence
still requires separate effect and readback qualification.
Exact-tab expiry considers claims that protect that target. Browser or desktop
retirement evaluates current claims within the wider affected resource scope.
Retirement preflight joins selected and peer launch evidence in fresh
operation-local SQLite snapshots. It does not reload the aggregate per field or
cache authority across passes; effect admission and publication retain their
independent current-state checks.
_Avoid_: Global runtime lock, browser readiness, profile access policy

**Initial launch recovery**:
Inspection and reconciliation of the original launch by profile and launch ID
before a managed task exists. An occupied profile can be reused when the exact
live browser is attachable and existing policy authorizes attachment. Otherwise
the operator can keep it open or close the exact blocking window. Closure
outside Agent Browser is valid evidence when the owner verifies that the
profile is now vacant and the original launch can no longer start. The owner
verifies both conditions under the same launch admission guard, settles the
original claim, and preserves its history. The next Open request runs this
reconciliation automatically and continues if admission succeeds. Background
reconciliation may settle the claim and leave the profile vacant until an Open
is requested. An original launch still in flight returns its launch ID and a
supported status check. A claim's age does not resolve it. A verified reboot of
the host that owned the attempt ends its prior-boot worker and process
instances. The owner still checks current profile occupancy before settling the
claim because a browser can start again after boot. A service restart alone
does not establish that the browser or an earlier launch worker exited.
Retrying the same Open joins the original launch or returns its recorded
outcome. A distinct Open can launch after the earlier claim is settled and
current admission succeeds.

**Native idle retirement fence**:
The provider's durable exclusion of new native viewer admission during one
exact application retirement operation. Its monotonic slot revision and
operation digest prevent stale requests from borrowing another operation.
A typed observation or prepared receipt is not browser-close authority.
Application custody must precede preparation and retain unknown effects;
neither a timeout nor dropping a local guard settles the native fence.
The automatic-close candidate joins this fence to application custody; source
sequencing tests remain separate from native workflow and installed acceptance.

**Browser activity reservation**:
A passive Runtime SQLite veto on automatic retirement of an admitted command's
published root. Admission and retirement serialize in one writer transaction.
Successful command acknowledgement retains the veto until session publication
removes it atomically. An unknown effect retains custody, not replay authority.
Reservations require at least reader schema 3. This record owns
neither command results nor tab-creation replay.
Original published kernel evidence is frozen at admission, never backfilled for
legacy rows. Positive original-process exit settles only its resource veto;
unknown command history remains. Evidence and ended-resource settlement require
reader schema 4. Unavailable readback vetoes replacement before launch.

**Idle retirement custody**:
The Browser Runtime's durable exact-baseline intent, native preparation, close
attempts and conclusive settlements. Duplicate attempts require original
readback. Session publication and custody commit together before native fence
completion. The first claim atomically promotes the private database to schema 2
so a schema-1-only reader cannot ignore this obligation.
Later supported database promotions preserve existing retirement and activity
records. Each custody feature keeps its own minimum schema version.
Pending scopes fence conflicting SQLite publications and launch/recovery
admission in the same writer transaction; unrelated profiles remain usable.
Physical attempt admission reads the current durable record atomically; a
matching generic CAS replay cannot authorize a duplicate close.
Preparation admission also distinguishes one fresh attempt from original
readback. Known preparation with no admitted effects can reconcile through
unchanged-state publication; unknown preparation with no fence cannot.
Browser command delegation checks current durable profile custody before tab
acquisition, creation, navigation, focus and command execution. This check denies
already-pending retirement; it does not yet establish atomic admission against a
concurrent retirement start. Process-liveness observations remain available.
Normal close confirmation distinguishes positive OS absence from observation
failure. An unavailable census retains an unresolved outcome; original-process
identity across PID reuse requires separate evidence.
A new retirement scope copies immutable published launch kernel evidence. Claim
admission verifies that join in its SQLite writer transaction and retains the
frozen value across restart. Admitted runtime effects and target readback use the
frozen scope. A new kernel start may prove the original ended, never authority
over its replacement. Live-target readback attaches only to the verified original
browser; failed observation or missing legacy identity supplies no close authority.
New groups preflight original kernel evidence across every selected assignment
before new claims, native preparation or attempts. Missing legacy evidence defers
without creating obligations; existing unresolved operations retain exact readback.
Native workflow and installed qualification remain separate.

**Request provenance**:
The immutable causal identity carried from ingress through admission, execution, terminal response, job, event, trace, and incident records.
_Avoid_: Log message, caller label, lane selector

**Daemon command**:
A requested browser or control-plane operation executed in the serialized native runtime.
Control-plane status requests, including `worker_status`, stay on their runtime
lane and do not execute against a managed browser task with the same name.
_Avoid_: Action handler, request handler

**Service State**:
The durable authority for managed profiles, browsers, tabs, routes, leases, jobs, and their lifecycle evidence.
Retirement retains shared Service State admission for a coherent snapshot and
an independent exclusive retirement fence for effect serialization. Diagnostic
reads remain available; controller and handoff commits remain fenced. The
retirement fence's owner attribution is distinct from the shared state lock.
_Avoid_: Dashboard state, runtime cache

**Verified recovery generation**:
A saved set of mutually consistent records that has passed integrity checks for recovery.
It establishes what was known when saved. Later commitments and current ownership may still require verification.

**Service State cutover**:
The point when the replacement store becomes authoritative for **Service State**. The previous store can no longer accept changes.

**Service State migration acceptance**:
Confirmation that the installed production service uses the replacement store and that operators can resume verified browser work after cutover.

**Startup reconciliation**:
The check after restart that compares retained records with current evidence to determine which work can safely continue and which outcomes remain uncertain.

**Runtime reset**:
Expiration of a host's previous-boot process ownership and live attachments after a verified reboot. Profile registrations, access rules, durable references and consequential operation outcomes survive.

**Recovery path**:
A supported next action that advances the original request, corrects its inputs or establishes what happened. It remains available when the service cannot read its own records.

**Authoritative record**:
The record whose owner decides which changes to a fact are valid. Other views of that fact can be rebuilt from this record.

**Restricted recovery**:
An operating state in which work can continue wherever the service can verify its prerequisites. Work that depends on missing or uncertain evidence remains blocked.

**Remote-view intent**:
The normalized desired browser, target, route, viewing, and control posture for an operator-visible browser acquisition.
_Avoid_: Remote-view request, open parameters

**Route-bound handoff**:
An operator-visible browser acquisition whose route, display, browser, target, lease, and proof identities agree.
_Avoid_: Remote desktop link, route open

**Acquisition lease**:
The exclusive pending or finalized claim that prevents two acquisitions from owning the same route-bound browser lane.
_Avoid_: Lock, checkout record

**Profile acquisition intent**:
A request by one authenticated service principal to obtain or reuse one managed browser lane for an exact profile and task without choosing internal browser, session, route, or lifecycle identities.
_Avoid_: Launch request, session request

**Profile acquisition owner**:
The deep in-process module that joins current Service State, access policy, coordination evidence, and runtime proof into one executable acquisition decision or exact denial. Service Access, recovery, and action runtime consume this decision and never reconstruct it from JSON or reason strings.
_Avoid_: Access-plan helper, recovery policy, launch policy

**Install convergence owner**:
The Rust module that owns desired workstation state, observed state, the sealed convergence plan, and the terminal receipt. Privileged shell code is an effect adapter and the dashboard consumes the owner's typed readiness result.
_Avoid_: Installer script, doctor warning, dashboard health heuristic

**Workstation writer custody**:
Evidence that one currently executing workstation mutation owns its coordinated operation. Process-start and PID-file identity distinguish that writer from retained diagnostics. Custody follows that process instance even if its executable is renamed or unlinked. Short physical locks protect claim transitions; warnings and historical PID text do not grant or withhold operator authority.
_Avoid_: Live PID alone, upgrade marker, permission grant

**Semantic contract oracle**:
Canonical acquisition and convergence scenarios plus invariants used to prove that HTTP, MCP, generated clients, dashboard projections, and execution admission all represent the same decision.
_Avoid_: Shape smoke, snapshot test, transport fixture

**Dominant blocker**:
The single current fact that determines why a profile acquisition cannot proceed, while all other relevant inconsistencies remain available as supporting evidence.
_Avoid_: Error list, first validation failure

**Recovery plan**:
A sealed, expiring, state-revision-bound proposal for the exact transitions needed to make one inconsistent profile acquisition safe to retry.
_Avoid_: Force unlock, repair script

**Recovery receipt**:
The durable result of checking and applying one Recovery Plan, including its preconditions, effects, compensation, terminal state, and acquisition retry outcome.
_Avoid_: Command log, success message

**Mitigation action**:
One bounded, idempotent, authority-preserving transition owned by the recovery plane and guarded by current evidence.
_Avoid_: Force operation, manual state edit

**Retained browser**:
A browser that remains alive across daemon or route transitions and whose existing ownership must be respected during recovery.
_Avoid_: Orphan browser, stale browser

**Service tab handle**:
The stable service identity that binds a managed tab to its browser, session, and current target evidence.
_Avoid_: Target ID, tab ID

**Operator-visible proof**:
The combined evidence that the intended browser target is visible and reachable through the authoritative operator route.
_Avoid_: URL readiness, route health

**Durable handoff**:
An opaque public identity that can reacquire current route and browser evidence without exposing an ephemeral provider address.
An exact live session/tab binding retains that session through inactivity until explicit closure or lifecycle failure; a dangling historical binding confers no retention or access authority.
_Avoid_: Guacamole URL, provider URL

**Desktop evidence episode**:
A bounded observation or interaction transaction that owns evidence selection, presentation admission, scene proof, capture, verification, restoration, and release for one browser workspace.
_Avoid_: Desktop screenshot request, capture mode

**Presentation slot**:
Scarce operator-visible desktop capacity binding one route, display, current scene, human posture, readiness generation, and cleanup obligation without owning the retained browser lifecycle.
_Avoid_: Route, virtual desktop

**Warm presentation pool**:
The ready minimum of presentation slots retained for low-latency human, recovery, and desktop-evidence admission while elastic slots may be added or reclaimed within pressure limits.
_Avoid_: Two-route pool, fixed desktops

**Capture-ready proof**:
Fresh evidence that the exact authorized browser scene is staged, topmost, maximized or at approved geometry, unoccluded, and still bound to its route, display, process, viewer, controller, and geometry identities.
_Avoid_: Browser visible, route ready

**Runtime environment**:
An isolated installation authority that owns one executable selector, generation store, runtime state root, socket namespace, supervisor identities, dashboard and authentication state, port allocation, provider namespace, garbage-collection scope, and acceptance receipts.
_Avoid_: Install mode, alternate port

**Development runtime**:
A non-production Runtime Environment for experimental builds whose installation, execution, validation, and reclamation cannot select, restart, mutate, or claim acceptance for the production Runtime Environment.
_Avoid_: Debug binary, staging flag

**Build admission**:
A bounded claim on current host compilation capacity derived from memory, swap, CPU, disk, active build claims, and configured reserves.
_Avoid_: Cargo lock, unlimited parallel build

**Environment receipt**:
Evidence that binds an installation, process, dashboard, ingress, validation, or cleanup result to exactly one Runtime Environment identity.
_Avoid_: Install log, shared status

**Provider fallback**:
A best-effort retained-route outcome that preserves an existing browser without claiming normal managed control or creating another ownership lane.
_Avoid_: Successful reopen, automatic recovery

**Forward deadline**:
The route-bound open deadline for new effects, computed from the existing total job timeout after reserving bounded time for compensation.
_Avoid_: Operation timeout, extended timeout

**Compensation reserve**:
The final portion of the existing total job timeout available only to undo effects that the coordinator recorded as completed. It does not extend the public deadline.
_Avoid_: Cleanup timeout, grace period

**Scripted runtime**:
A deterministic test implementation of the route-bound runtime seam that records invoked effects and advances a fake clock without browser or live runtime effects.
_Avoid_: Mock browser, integration runtime

**Coordinator-owned completion**:
The worker signals timeout or cancellation through the route-bound token and retains the coordinator future until bounded compensation reports a terminal state.
_Avoid_: Post-timeout join, background cleanup

**Rollback quarantine**:
A terminal fail-closed acquisition record used when compensation cannot confirm every owned external effect before the total deadline. It removes active checkout and blocks an equivalent acquisition until explicit recovery.
_Avoid_: Partial rollback, cleanup warning

**Concrete owner module**:
A cohesive native module that owns a domain invariant and the operations that preserve it. Command dispatch and peer workflows import this owner directly.
_Avoid_: Action bucket, handler collection

**Runtime host**:
The singular active authority that executes daemon commands for all runtime lanes in one user installation.
_Avoid_: Per-session daemon, session process

**Runtime lane**:
A logical serialized command and ownership scope for one named browser session within the runtime host.
_Avoid_: Daemon instance, socket process

**Cleanup obligation**:
The durable duty to preserve a valid retained resource or reclaim it after its lifecycle becomes terminal.
_Avoid_: Best-effort cleanup, drop behavior

**Reclaimable runtime resource**:
A package-owned process tree, profile, display helper, transaction payload, or runtime generation whose lifecycle is terminal and which has no active ownership, lease, handoff, rollback, or process reference.
An uncorrelated display has no proven package ownership and remains protected,
including when another application owns it. Absence from Service State is not
cleanup evidence.
_Avoid_: Old resource, orphan

**Runtime convergence window**:
The bounded upgrade interval during which the old and candidate runtime generations may coexist while ownership transfers and rollback remains possible.
_Avoid_: Mixed steady state, maintenance mode

**Transitional facade**:
A temporary re-export-only module used while callers migrate to concrete owners. It is not an architectural owner and must be deleted before the final architecture gate.
_Avoid_: Compatibility owner, permanent facade

**Cohesive green checkpoint**:
A durable commit that binds one interdependent remediation invariant to its focused validation and rollback boundary. Plan 0106 uses these checkpoints instead of reconstructing retroactive one-commit-per-responsibility history; the 615-record responsibility and packet ledger remains intact.
_Avoid_: Retroactive packet commit, grouped unvalidated change

**Native desktop demand**:
A new browser's need for a free Remote View desktop. Pool preparation keeps the configured warm minimum and acquires additional assignments only when observed desktops are occupied, bounded by provider policy. Sessions reusing one live profile browser reuse its desktop. After proven process absence, ordinary replacement prefers vacant eligible capacity and follows the persisted wrap cursor at the limit; explicit placement stays binding. Replacement custody preserves prior launch history without claiming release of a shared desktop.
_Avoid_: Session count, eager maximum reservation, presentation slot

**Graceful host restart**: The exiting host removes authentication metadata only while it owns the endpoint and matching token. Ordinary commands on an existing managed task check and attach its recorded live browser before using its tab, including headless named sessions. Physical recovery stays with the existing fenced owner.

**Supplied tab task metadata**: Original creation context belongs to the actual tab and its recoverable target capsule. Descriptive service, agent, human, origin, task, purpose and request/job labels are explicitly supplied, never identity proof. Unknown attribution stays unknown. Agent-facing MCP task creation requires service, agent and concrete task labels and records its known agent origin. CLI and queued remote-view task creation require those labels and an explicit origin before effects; a local or authenticated principal does not substitute for descriptive context. Dry-run planning and sharing an exact existing target preserve original context. Inspecting or changing link lifetime does not replace creation context. Properties shows recorded creation time independently of attribution and recovers original context only from the same retained logical tab. Profile display names are mutable; stable profile IDs and data directories are not renamed. One-way promotion moves a disposable profile into the durable catalog atomically with removal from disposable cleanup eligibility. Normal browser and tab idle lifetimes remain separate.

**First human use**: A durable first-human-use timestamp follows provider-qualified native viewer use joined to the current exact handoff/tab/target and native focus, independently of originating attribution. Agent readiness or rejected context cannot establish it, and duplicate acknowledgement cannot advance it. Opening a prepared human handoff consumes its pending hold through the same qualified owner operation. Native/HTTP acceptance remains distinct from owner fixture qualification.

**Native handoff observation**: Private continuation context joins one handoff/tab/target to the provider assignment and lifecycle/viewing generations without granting access. Registration intent survives owner restart. Pending and expired observations do not establish use; replay cannot advance the first-use timestamp. A new pending-human hold invalidates old observation bindings, and a changed provider epoch requires fresh registration through the same durable link.


**Compact native workspace**: The native desktop is the main working surface.
Use a restrained neutral palette without the former green theme, compact
chrome and a collapsible/resizable browser-tab rail. Handoff management is
on demand through a small SVG control in the rail, opening the operator-approved
content-sized animated drawer;
the handoff table does not permanently occupy the desktop. This supersedes
the original A/B/C table-placement proposals.

**Workspace presence sample**: Read-only descriptive browser, target and native
window evidence. Native provider reads run in one background worker. A cached
sample retains its original identity and elapsed age; serving it does not renew
confidence, tab lifetime or viewing authority. Unknown evidence stays unknown.

**Native challenge assistance**: Bounded current OCR classification and explicit human takeover/return through the existing Native handoff. Clearance and protected application admission are separate checks; classification grants no attempt authority. Optional automatic assistance adds bounded passive observation and one owner-derived registered checkbox attempt per task in the existing task-operation journal. It requires a verified CDP origin, exact profile/SitePolicy membership and one enabled captcha_solve provider whose configRef is agent-browser:remote-view-native:v1. Native hCaptcha OCR variants require strong same-frame branding and unique registered checkbox pixels; this visual corroboration adds no input authority. Family, action and provider identities remain distinct. CDP-free tasks use human assistance; pending or uncertain originals cannot replay.

Static image rounds require the distinct opt-in configRef agent-browser:remote-view-native-image-static-3x3:v1 and explicit SitePolicy provider membership; an empty list grants no image authority. An agent reasons from current Native pixels and proposes returned candidate IDs; the owner derives coordinates and binds the original frame, task, window, control and cumulative budget. The supported static3x3 bus round permits at most four tiles plus Verify and one attempt within its60second evidence bound. Checkbox limits remain unchanged; new observations or families cannot renew consumed attempts. Unsupported or dynamic puzzles remain intervention. A separately granted hcaptcha-image-grid-3x3-two-round-v1 profile/config permits two complete refreshed grids under the same original task and60second deadline, at most10clicks/30pointerevents. Its three-field imageAttempt adds originalRequestId, anchoring immutable first-row history while later rows retain cumulative round state. All nine owner-derived interior tile hashes must change; physical/control/policy/ROI context must stay fixed. Partial, loading, rejected and ambiguous progress stop; captures and task changes cannot renew that original. The single-round authority and click limits remain unchanged.

Image capture scope defaults to complete_window. Explicit complete_puzzle_region requires a declared ROI before fresh capture and owner-derived completeness of prompt, brand, nine cells and Verify inside it. Original ROI/SHA and whole-window context fences stay fixed; honest partial-window metadata is not whole-window clearance. Legacy evidence is not reinterpreted, and independent application verification remains separate.

**Clarification question**: An unresolved source-linked material choice whose
prerequisite answers must be verified before it is ready to ask.

**Clarification answer**: A receiver-authenticated event bound to the exact
question and candidate digests. It is independent of procedure approval;
unverified answer history blocks further rounds without inventing consent.

**Download source proof**: A currently verified local browser process and endpoint.
A qualified attachment retains its original PID/start/executable proof for live
revalidation; that proof grants no child-process lifecycle ownership.

**Fresh-repeat receipt**: An existing receiving-application verifier's proof for
an exact executed candidate/task, requested dates, report and actual artifact.
Its verification assertions are independently read, not supplied as request labels.

**Teaching promotion**: Within the reviewed teaching workflow, an immutable
same-store lineage step selected only after
revalidated operator review and fresh-repeat proof. Previous accepted bytes remain;
stock MCP treats saved promotion metadata as inert.


**Native image evidence clock**: Owner-minted Linux elapsed readings bound to the producer and receiver's exact boot. Image age and the first immutable round deadline use this domain; wall timestamps remain diagnostics. Later rounds cannot renew the deadline, change domain, cross boots or fall back to wall time after qualification fails. Legacy receipts and unsupported platforms retain their strict wall-clock guards. Client receiving timers use elapsed time; a projected wall deadline is not input authority.


**Local validation requirement**: A selected public check and its declared inputs
for one reviewed changed slice. A broad tier or a passing caller-selected subset
does not establish complete coverage.

**Validation input closure**: The declared repository bytes, check/executable
identity, selected external source/dependency identities and environment that a
local check qualifies. Source HEAD and dirty status are locators, not byte proof.

**Local readiness assessment**: Read-only comparison of current selected
requirements with complete terminal source-bound evidence. Missing, failed,
interrupted, mismatched, stale or unresolved coverage remains a hold. Readiness
grants no merge, installation, browser or credential authority.

**Validation evidence reuse**: A new attributable decision that accepts an
existing passing result only after its requirement and relevant declared input
closure are verifiably unchanged. The original receipt remains immutable.

**Owner release evidence for recovery**: A current owner inventory record that
matches every field of a retained launch assignment except its terminal released
state. After proven profile-process absence, the exact record is retained beside
immutable launch custody and permits replacement admission against an unchanged
browser baseline. It does not establish locally performed cleanup, retire peer
work, acknowledge input or authorize a second launch after an uncertain result.

**Lost task retirement**: An owning-service transition for an explicitly
abandoned exact task whose original Linux process belongs to a different boot.
It requires qualified original process custody, frozen task/browser/selection
and control identity, current absence and profile-occupancy evidence. Local task
metadata and an immutable operation receipt become terminal atomically. The
receipt survives task removal and never claims a blank page, provider cleanup,
authentication or renewed credential authority. Source issue650 and Auth issue339
retain the producer, consumer and installed qualification boundaries.

**Interrupted-close mode restoration**: A confirmed choice on the original
conversion can restore its previous mode after fresh exact-original exit proof,
without launching the obsolete requested mode. Live or unverified originals,
replacement uncertainty, profile custody and immutable request history remain
separate guards.


**Application-specific browser automation (ASBA)**: An independent browser
service built around one application. ASBA SDK enables an application to
embed that service and manage its own browser workflows.

**Authentication journey**: The work from a request for application access
through sign-in, recovery and verification of the intended account and workspace.
Compatible requests can share a journey while each retains its own access check.

**Authentication coordinator**: The single owner of an **Authentication journey**
that coordinates providers, application requirements and any human participation.
Credential custody remains with the authorized service.

**Identity provider**: The organization or service that establishes identity
for an application. Its sign-in result alone cannot establish access to the
requested application workspace.

**Authentication method**: A way to establish or confirm identity during an
**Authentication journey**. An **Identity provider** can offer several methods,
and the same method can be available through several providers.

**Authentication capability**: A supported way to establish access for a
particular application, identity provider, method and browser environment.
Its **Capability qualification** is scoped to the applicable account or tenant.

**Authentication capability registry**: A persistent record of declared
**Authentication capabilities**, their requirements, evidence of readiness,
known limitations and most recent successful verification.

**Access check**: An observation of whether the intended account can use
the requested **Application capability** in the intended workspace.

**Journey participant**: A request that shares an **Authentication journey**
and retains its own required outcome and **Access check**.

**Journey compatibility**: Agreement on profile, application, intended
identity, tenant, workspace and authorization scope that allows requests to
share an **Authentication journey** without disrupting one another.

**Unnecessary prompt**: An operator question that an agent could resolve
from the authorized task, current application evidence or supported recovery.
Mandatory human verification and unresolved identity choices are excluded.

**Uncertain outcome**: An action whose effect has yet to be established.
The original action requires reconciliation before any repeat.

**Login progress**: A bounded read-only public projection of Auth-owned request evidence. Selection, submission, confirmed actionable delivery, control metadata and unknown input are distinct. The projection provides a supported next observation, never credential authority or proof of application access.

**Login episode continuation**: An observed supported input sequence under one scoped episode. Acknowledged prefixes never replay; runtime step budgets can extend, settled episodes can renew, and unresolved input anywhere in the task requires original reconciliation before another episode.

**Scoped override working set**: Configurable active grant count with archived original grants resolved under identical task/action/request/effective-policy checks. Archival and capacity updates do not expand permission. Effective permission changes revoke active and archived originals permanently. The archive remains in the policy document and does not promise smaller serialized state.

**Artifact reference admission budget**: Live configurable bound for new retained artifact references. The pre-effect adapter checks the current limit; post-effect custody always retains completed metadata even if another caller lowered that limit. Originals remain available and destination permissions are unchanged.

**Qualified Native freshness**: Owner-minted service-time bounds and epoch/counter continuity carried with Native capture evidence. Freshness-dependent input uses the supported StableTime observation instant and uncertainty, never WSL wall/boot extrapolation. Legacy captures require fresh qualification; timing failures preserve independent inspection and original uncertain-input custody.

**Legacy job deadline evidence**: Existing wall-clock submitted/started metadata is historical attribution, not reliable elapsed-time proof. Unqualified legacy starts cannot automatically terminalize running jobs. Current-owner cancellation and positive process-exit evidence remain separate authorities.

**Interrupted legacy profile lookup**: A read-only service query whose matching service-minted connection proves its original host ended. Worker records take precedence. Missing or conflicting evidence preserves uncertainty. Reconciliation records interruption once without repeating the request.


**Qualified retention origin**: Immutable service UTC bounds and reviewed relative lifetime retained with Auth/challenge deadlines and finite handoffs. New effects require trustworthy bounds; unknown legacy origins are not invented. Exact authenticated return, read-only inspection and completed original replay remain independent where their owner contract allows it. Qualified finite handoff publication atomically guards runtime schema8, including against later schema7 settlement downgrade.

**Sealed profile deadline admission**: Public recovery/reset commands use the supported service bounds against an existing sealed absolute expiry without changing the plan identity. A straddling interval is uncertain, not expired. Authenticated completed originals replay before fresh time or route checks; time qualification is acquired outside the global state writer.

**Startup admission ownership**: Kernel-owned persistent descriptor for current cold starts, with positive process absence required for legacy admission. File age is incidental metadata and cannot reclaim a live owner. Exact warm reuse precedes cold admission.
