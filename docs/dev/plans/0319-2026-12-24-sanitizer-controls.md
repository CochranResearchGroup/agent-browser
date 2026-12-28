# P319 Manage Sanitizer across Agent Browser

Status: OPEN

Roadmap: P319

Product lane: PL-PLATFORM

Owner: ecochran76

Follow-up to closed P318 (#1010). ADR 0020 and the domain glossary govern.
[Spec #1030](https://github.com/CochranResearchGroup/agent-browser/issues/1030) tracks delivery. GitHub owns current blocker and assignment state.
No runtime changes or production rollout are authorized by this plan.

## Current State

Coordinate P319 across Agent Browser, Sanitizer and ASBA SDK. Preserve completed
work and track remaining changes in their owning repositories with explicit
dependencies. Use #1042 as the single integrated installed acceptance milestone.

Local implementation and fixture validation are in progress. Installed
acceptance remains open.

## Problem Statement

An agent can have the installed browser tools and a running Sanitizer service
yet receive only a request for a supervised session. Agents cannot tell whether
protection is disabled, unavailable or working from that refusal.

The operator cannot find Sanitizer on an ordinary installed dashboard.
The current panel needs an expanded browser rail, a live selection and a
privately bound status response. A successful Native viewer receipt proves
desktop delivery alone. It says nothing about protection of agent observations.
An operator needs to know what an agent can see, change that decision during
work and recover ordinary automation without losing control of the browser.

## Solution

Make status available through ordinary CLI and MCP entry points. Agent Browser
establishes the trusted connection internally. A fresh agent can verify what
it receives without configuring a socket or learning a special launch sequence.

Keep a shield beside SiteGuides and a contextual shield in Remote View.
Open one management experience with Overview, Protection settings, Profiles
and applications, Rules and lists, and Diagnostics and previews. Reuse the
shared Sanitizer service and editor. Keep operator control available through
Codex and the CLI even when the service is unavailable.

## User Stories

1. As an operator, I want a visible shield before opening a tab, so I can configure the first session.
2. As an operator, I want labeled states in the collapsed rail, so color is optional.
3. As an operator, I want the selected tab's effective protection beside connectivity and last delivery, so I can tell whether data actually passed through Sanitizer.
4. As an operator, I want to discover the ASBA installation and repair missing configuration without disturbing other consumers.
5. As an operator, I want a master switch that restores ordinary automation everywhere during upgrades.
6. As an operator, I want a global default and persistent per-profile exceptions, so I can roll out protection gradually.
7. As an operator, I want live changes to preserve tabs and login state wherever safe.
8. As an operator, I want all browser-mediated channels covered without modifying each workflow.
9. As an operator, I want the Remote View shield to open the same controls for the exact application, browser and page.
10. As a rule owner, I want shared lists scoped by application, profile, website, URL pattern and page title.
11. As a rule owner, I want to edit drafts, compare them with active rules, activate them and roll back.
12. As a rule owner, I want private comparisons of the same original screenshot, accessibility snapshot or DOM result with both processed variants, matched rules and timings.
13. As an operator, I want a visible outage warning and protected reads withheld while the shared service is unreachable.
14. As an operator, I want to disable integration through Codex or CLI during an outage without needing the editor.
15. As a Codex operator, I want direct natural-language instructions and authorized standing instructions honored without a second confirmation.
16. As an operator, I want temporary changes scoped to my current task unless I specify session, profile or global scope.
17. As an operator, I want to authorize particular originals separately for a specific task.
18. As an operator, I want to see active overrides, their agents, scope and expiry, and revoke them immediately.
19. As an operator, I want completion, cancellation and deadlines to restore and verify settings even after interruption.
20. As a peer user, I want a delegated exception to leave my protection unchanged.
21. As an agent, I want my effective status and actionable refusal reasons without access to private rules or previews.
22. As an operator, I want content-free records of who authorized and executed a change and how it ended.
23. As an operator, I want policy and rules preserved through restart, reboot, upgrade and rollback.
24. As an operator, I want proof on the installed product before declaring the controls available.
25. As a rule owner, I want profiles to keep their rules across renames so that a reused name cannot inherit another profile's access.
26. As an operator, I want to see every consumer of a linked rule before activation so that I can choose a private copy when needed.
27. As a job owner, I want each run and later retrieval checked against current policy so that a schedule cannot extend an exception.
28. As an operator, I want a visible global suspension deadline that survives reboot so that I can safely troubleshoot upgrades.
29. As a task owner, I want verified subagents to inherit only the intended exception so that I can delegate without exposing originals.
30. As an operator, I want to find and revoke grants in activity history so that I can verify restoration without logging private content.
31. As an operator, I want compatible upgrades and rollback across the three products so that I can keep working through a regression.
32. As an agent, I want to check Sanitizer availability before opening a tab so that I can diagnose missing setup without operator privileges.
33. As an agent, I want to open and continue a protected task through my usual tools so that I can act on safe content without manual configuration.
34. As an operator, I want an existing profile exception preserved when I activate the global default so that unrelated work keeps its intended policy.
35. As an operator, I want a fresh agent to demonstrate masking and safe interaction so that I can verify the installed workflow independently of service health.

## Implementation Decisions

- Separate read-only capability discovery from session-specific effective policy.
  Report an unresolved binding until the task and profile are known. Keep
  operator delegation separate from agent self-status. Preserve supervised
  clients while removing caller setup from ordinary launch and continuation.
- After acceptance, require explicit operator activation for protection by
  default on inheriting profiles, including new ones. Preserve saved exceptions.
- Coordinate local changes across Agent Browser, Sanitizer and ASBA SDK.
  Extend the shared editor and engine with additive profile rules. Adapt the
  ASBA consumer to the protected browser lifecycle and test existing workflows.
  Discover the shared installation automatically and offer coordinated upgrades
  without silently replacing a running service. Keep the shield available
  before tab selection and throughout setup, disablement, outages and upgrades.
- Require installed evidence across dashboard, Native Remote View, ASBA,
  CLI, MCP, HTTP, JavaScript and background jobs. Include scheduled work and
  retrieval of records created while disabled. Exercise recovery and confirm
  that clients inherit the current policy without workflow changes.

- Agent Browser owns integration policy and delivery enforcement. Sanitizer
  owns shared rules, mandatory protections, authorized processor outage policy
  and the editor. Remote View owns the desktop and contextual entry. Reuse
  the existing trusted supervisor and authenticated operator boundary. Keep
  provider changes with their owner. Coordinate shared interfaces before edits.
- Master off wins over all profile settings. Master on restores the saved
  default and explicit Inherit, Always enabled or Always disabled choices.
  Preserve the development opt-in default. Keep durable preferences outside
  executable generations. A temporary exception overlays its authorized scope
  without overwriting saved settings. Never widen a request to resolve a conflict.
- Bind displayed status to the actual selection. Distinguish green active,
  gray disabled, amber reduced protection or authorized processor passthrough,
  red unavailable or blocked, and outlined unknown or unconfigured. Use text,
  icons and tooltips. Never infer protection from connectivity or present a
  global preference as proof for a tab. Clear stale status and editor links.
- Validate trusted operator provenance independently of agent login, prompts,
  browser content and tool results. The operator's explicit direction takes
  precedence over repository defaults within their authority. Keep platform
  and independent access controls intact. Reject agent self-authorization.
  Document how the trusted host conveys a direct or standing instruction.
  If provenance cannot be established, report the missing binding.
- Carry operator, agent, action, scope, lifetime and restoration outcome in a
  content-free audit record. Separate configuration from original access.
  Revoke immediately and reconcile expiry after interruption. Re-evaluate
  current settings so restoration preserves subsequent operator decisions.
- Enforce one mode per runtime. Isolate conflicting tasks before delivery.
  Recheck pending observations on policy changes, invalidate references and
  preserve authentication when safe. Withhold unsafe results. Never retry
  an uncertain action, relax policy on failure or claim to retract earlier data.
- Cover CLI, MCP, HTTP, JavaScript clients, agent-facing dashboard endpoints,
  background work and ASBA calls through Agent Browser. Include protected
  DOM, accessibility and images plus metadata, artifacts, diagnostic and
  historical reads. Deny unsupported channels. Recover ordinary automation
  including evaluation with integration off and no service installed.

## Testing Decisions

Default rule copying to a shared link. Show the affected profiles and offer an
independent copy. Verify that later edits reach only linked profiles.
Verify that renaming a profile preserves rule assignments, recreating its name
starts fresh and explicit copying works. Test combined application and profile
masks, the impact preview and immediate propagation to both consumers. Withhold
ambiguous historical reads and exercise operator recovery. Change policy between
scheduling, execution and delivery and verify exception expiry at each step.

Exercise compatibility checks, configuration preservation and rollback across
Agent Browser, Sanitizer and ASBA SDK. Verify the master switch during a failed
upgrade. A clear trusted Codex instruction to disable protection for one task
must take effect without another confirmation and restore on task completion.

Use the public installed workflow as the acceptance boundary. Start with
no caller-supplied connection. A running service or successful status response
alone cannot pass a protected delivery check. Reuse the P318 fixtures below.

Test observable outcomes through three workflows with synthetic data.

1. Authenticated operator workflow. Exercise the actual dashboard and Native
   viewer at full and collapsed width with no selection, changing tabs, missing
   service, stale replies, wrong owner and all status modes. Verify real shared
   editor navigation, draft comparison and rollback. Extend P318 operator and
   same-capture fixtures. UI rendering alone cannot prove agent delivery.
2. Agent workflow. Use the same synthetic sensitive marker and safe control
   through each supported entry point. Assert the delivered outputs, stable
   safe actions, unavailable channels, isolated peers, outage and recovery.
   Exercise trusted Codex delegation, forged requests, revocation, cancellation,
   expiry and restart. Extend P318 gateway and client parity checks. A supervisor
   fixture alone cannot establish installed wiring.
3. Installed acceptance. Pin source, binary, generation and shared service
   identity. Use disposable profiles, authenticated operator access and the
   real delivery paths. Verify ordinary automation with integration off,
   enable, compare and activate a draft, inspect protected DOM and screenshots,
   change a live rule, test scoped delegation and outage recovery, disable,
   re-enable and restore the previous state. Verify both shields, dashboard
   health, cleanup and peer continuity. Record redacted evidence and timings.
   Keep acceptance open if any required consumer, binding or control is missing.
   Use isolated upgrade and failure fixtures for disruptive scenarios.

## Out of Scope

Agent-authored rule proposals are deferred.

A second rule engine or viewer, hostile-code isolation, managing unrelated
ASBA traffic, bypassing independent permissions, changing production defaults
automatically, and importing real customer captures into tests or issue reports.

## Further Notes

P319 owns Agent Browser control and enforcement changes. Preserve P316
discovery and P318 supervised compatibility. Keep repository guidance, CLI help,
dashboard copy and public documentation aligned with each delivered behavior.
Ticket completion requires evidence for its own criteria. Final acceptance
requires the installed workflow. No change in this plan reopens P318.

## Delivery tickets

The numbers below refer to GitHub issues. Each ticket must demonstrate the stated behavior through its public interface.

### [#1031](https://github.com/CochranResearchGroup/agent-browser/issues/1031) Persistent dashboard shield

Blocked by: None

Show a shield beside SiteGuides and open the five management sections.

- [ ] Verify keyboard and screen reader access, collapsed and expanded rails, no tab, no configuration and disabled states.
- [ ] Show the right label, icon and tooltip for every status. Discard stale selection responses and never expose private controls to agents.

### [#1032](https://github.com/CochranResearchGroup/agent-browser/issues/1032) Shared service discovery and setup

Blocked by: None

Find the compatible Sanitizer service used by ASBA and guide setup when it is missing.

- [ ] From an ordinary CLI and MCP client, discover availability before opening a tab without a supplied socket. Report missing setup and unresolved session policy accurately without exposing private rules.
- [ ] Demonstrate absent, compatible, incompatible and unreachable installations. Do not silently replace a shared service.
- [ ] Prove disabled operation without dependencies and distinguish registration, connectivity and last protected delivery through operator diagnostics.

### [#1033](https://github.com/CochranResearchGroup/agent-browser/issues/1033) Trusted Codex and CLI delegation

Blocked by: None

Let the operator request effective status through Codex and the CLI with verifiable authority.

- [ ] Exercise the installed trusted host without manual connection setup. Verify self-status alone grants no operator powers.
- [ ] Demonstrate direct natural-language and authorized standing instructions through the trusted host without repeat confirmation. Reject expired, forged, replayed and out-of-scope instructions, including webpage, file, email and tool content.
- [ ] Show agent self-status separately. Bind operator, executing agent, scope, action and lifetime. Prove an authenticated agent cannot self-authorize. Keep audit records content-free.

### [#1034](https://github.com/CochranResearchGroup/agent-browser/issues/1034) Persistent settings and offline recovery

Blocked by: #1031, #1032, #1033

Change master, global default and profile settings from the panel, CLI and authorized Codex instructions.

- [ ] Prove master off wins over Always enabled and restores ordinary evaluation offline. Master on recovers the saved settings. Show effective and configured values separately.
- [ ] Exercise all profile choices, live changes on a single tab, fresh references and persistence across restart, reboot, upgrade and rollback. Confirm no automatic enablement.

### [#1035](https://github.com/CochranResearchGroup/agent-browser/issues/1035) Shared editor and private comparisons

Blocked by: #1031, #1032, sanitizer#38

Open the shared editor from the dashboard and compare the same original capture with active and draft results.

- [ ] Verify list assignment by application, profile, site, URL pattern and title, rule editing, activation and rollback. Show matched rules and timings for DOM, accessibility and images.
- [ ] Exercise actual owner and denied agent access. Keep original data out of ordinary responses, logs and issue evidence. Clear stale links on selection or access changes.
- [ ] Before activating a linked change, show every affected application and profile, private comparisons, version history and one-step rollback. Honor explicit authorization without redundant confirmation.

### [#1036](https://github.com/CochranResearchGroup/agent-browser/issues/1036) Contextual Remote View shield

Blocked by: #1035

Reach the same management experience from the authenticated Native desktop.

The source hook uses the existing Native viewer toolbar and shared editor.
It revalidates the authenticated viewer lease and exact page selection before
serving contextual editor or preview requests. Installed Native wiring and
desktop transport remain part of #1042.

- [ ] Verify exact browser, application and page selection across switching, navigation and reconnect. Refuse stale or incorrect bindings.
- [ ] Use the existing viewer and its owner-approved integration. Preserve human visibility and access boundaries even with protection off or unavailable.

### [#1037](https://github.com/CochranResearchGroup/agent-browser/issues/1037) Live enforcement and shared browser isolation

Blocked by: #1034

Apply effective settings to the next agent observation without exposing in-flight results or changing peer protection.

- [ ] Prove protected DOM, accessibility, screenshots and interactions on a live tab. Reject stale references and unsafe operations. Preserve authentication where safe.
- [ ] Exercise conflicting modes in a shared browser. Isolate incompatible tasks or withhold delivery pending safe isolation. Never silently change peers or replay uncertain actions.

### [#1038](https://github.com/CochranResearchGroup/agent-browser/issues/1038) Consistent coverage across clients

Blocked by: #1037, #1055, #1056, asba-sdk#265

Run the same workflow through CLI, MCP, HTTP, JavaScript, dashboard agent endpoints, ASBA and background jobs.

- [ ] Use synthetic markers and safe controls to verify both modes without caller opt-in. Check metadata, console, network, errors, downloads, artifacts and history on retrieval.
- [ ] Withhold unsupported channels and verify ordinary automation returns when disabled. Publish a channel-by-channel evidence matrix with omissions visible.

### [#1039](https://github.com/CochranResearchGroup/agent-browser/issues/1039) Temporary overrides and restoration

Blocked by: #1037

Delegate an exception for the current task and manage it from the dashboard.

- [ ] Exercise default task scope and explicit session, profile and global scope. Display active overrides, actor, scope and expiry. Revoke immediately and prevent peer leakage.
- [ ] Verify restoration after completion, cancellation, deadline and restart without overwriting newer decisions. Audit authorization and restoration outcomes without sensitive content.
- [ ] Test explicit global disablement across agents and jobs, timed warning and countdown, and unaffected unrelated ASBA activity. Verify editable standing instructions and emergency CLI and Codex control with the dashboard, editor and service offline.
- [ ] Exercise verified same-task descendants, unrelated peers, cascading revocation and filterable activity history. Confirm that a task exception cannot expand into global control.
- [ ] Reboot during a timed suspension and retain its original deadline. Test uncertain time, early global re-enablement and a superseded timer firing after a newer decision.

### [#1040](https://github.com/CochranResearchGroup/agent-browser/issues/1040) Delegated access to specific originals

Blocked by: #1035, #1039

Grant specified originals to one agent by default. Allow explicit inclusion of the verified task team.

- [ ] Verify explicit grant, correct task and requested content. Deny configuration-only permission, a different task, stale targets, expired or revoked access and independent access restrictions.
- [ ] Deny ungranted descendants and former team members. Test explicit team access and revocation. Prevent access through ordinary preview URLs, shared history or another agent's credentials. Keep original data out of audit records. Exercise containment on synthetic unauthorized exposure.

### [#1041](https://github.com/CochranResearchGroup/agent-browser/issues/1041) Outage handling and recovery

Blocked by: #1037

Warn the operator, withhold protected results and recover on the same tab without replaying an action.

- [ ] Distinguish service loss from optional transformations disabled and owner-authorized processor passthrough. Verify protected delivery resumes after recovery.
- [ ] Exercise emergency disablement through Codex and CLI while offline. Confirm ordinary operation and re-enable protection with fresh observations.
- [ ] Simulate failed restoration and verify withholding, a visible warning and recovery. During an incompatible upgrade verify that disabling integration restores ordinary browser features without uninstalling Sanitizer, losing settings or disrupting unrelated ASBA consumers.

### [#1042](https://github.com/CochranResearchGroup/agent-browser/issues/1042) Installed workflow acceptance

Blocked by: #1036, #1038, #1040, #1041, #1057

Prove the integrated operator and agent experience on an authorized installed generation.

- [ ] Keep P319 open until a fresh agent without special briefing uses the installed production runtime through ordinary CLI and MCP workflows. Verify effective status and actual masking of known synthetic values in both DOM results and screenshots. Repeat after a live rule change and outage recovery, then demonstrate ordinary automation with integration disabled. Use authorized test scope and restore prior settings. Passing does not activate the global default.
- [ ] Record source, executable digest, selected generation and shared service identity. Authenticate both shields, exercise real editor changes, and verify protected DOM and screenshot deliveries before and after live changes.
- [ ] Exercise scoped delegation, peer isolation, outage recovery, disable and re-enable. Restore previous settings, close disposable tasks and verify health and cleanup. Keep open for any missing installed path.
- [ ] Include evidence of a coordinated upgrade and rollback across Agent Browser, Sanitizer and ASBA SDK, with rules and settings preserved.

### Proposed clarification for #1054 under #1030

Blocked by: #1037

- [ ] Open, continue and close a disposable task through ordinary CLI and MCP without caller connection settings. Verify the bound profile policy and compare a masked marker with a usable safe control in the same tab.
- [ ] Refuse a mismatched continuation without disclosing content or replaying actions. Verify disabled operation without the service.

### Coordinated additions

GitHub owns the acceptance criteria for these tickets.

- [sanitizer#37](https://github.com/CochranResearchGroup/sanitizer/issues/37) Apply rules by stable profile identity. Blocked by: None
- [sanitizer#38](https://github.com/CochranResearchGroup/sanitizer/issues/38) Manage linked rules across consumers. Blocked by: sanitizer#37
- [#1054](https://github.com/CochranResearchGroup/agent-browser/issues/1054) Protect browser launch and continuation. Blocked by: #1037
- [asba-sdk#265](https://github.com/CochranResearchGroup/asba-sdk/issues/265) Run the real adapter through protected sessions. Blocked by: #1054
- [#1055](https://github.com/CochranResearchGroup/agent-browser/issues/1055) Enforce current policy on scheduled work. Blocked by: #1037
- [#1056](https://github.com/CochranResearchGroup/agent-browser/issues/1056) Protect retained observations on retrieval. Blocked by: #1037, sanitizer#37
- [#1057](https://github.com/CochranResearchGroup/agent-browser/issues/1057) Coordinate upgrades and rollback. Blocked by: #1032, #1034, sanitizer#38, asba-sdk#265
