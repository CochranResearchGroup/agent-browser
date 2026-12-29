# Protect agent observations across the browser session

Filtering screenshots alone leaves the same information available through DOM reads and other browser channels. In a protected session, Agent Browser will route ordinary snapshots, screenshots and browser-mediated DOM results through the independent Sanitizer service and block any agent channel that cannot enforce protection. Sanitizer owns private rules, transformations and restricted delivery, while Remote View preserves the authenticated human's original desktop.

Start with opt-in qualification. Once compatibility and reliability are established, the authorized human operator decides when to make protection the default. Qualification alone never changes the operator's settings.

## Installed availability

Agent Browser manages the connection for ordinary CLI and MCP clients, including Codex and Claude Code. Agents need no special launch instructions or environment variables. They can inspect effective policy and request changes. Weakening protection requires operator authorization.

Apply the same policy to new and existing sessions, dashboard agent results, automation through ASBA and scheduled or unattended jobs. Show that policy in Remote View while preserving the authenticated human's original desktop. Independent ASBA activity retains its own controls.

After installed acceptance, the intended global default is protection on, including for new profiles. Changing the default requires explicit operator activation and preserves profile overrides.

## Automation and compatibility

Preserve supported DOM structure and types where safe. Treat page-derived keys and attributes as content. Keep element references usable for actions without revealing concealed values. Restrict arbitrary JavaScript in protected sessions and provide reviewed DOM operations. During development the operator must be able to disable the integration and recover existing automation, including arbitrary evaluation. A failed protected operation must never trigger that switch.

Apply the same protection to metadata, console and network output, errors, downloads, artifacts, diagnostics and history on retrieval. Withhold unsupported results. Respect Sanitizer's owner-controlled settings, including explicit processor outage policy, mandatory masks and validation. Agents cannot relax these settings on their own. Activation or rollback invalidates pending observations and governs the next read on the same tab without restarting the browser.

Use ASBA SDK as the reference for observation delivery and operator experience. Keep rule management under Sanitizer's authority.

## Operator controls and qualification

Separate the operator's integration switch from Sanitizer's protection settings. With integration disabled, ordinary automation must work without Sanitizer. Across operator surfaces distinguish integration disabled, protected, optional transformations disabled, outage blocked and owner-authorized outage passthrough. Show connectivity and the last successful protected delivery separately.

Provide a dashboard Sanitizer section and a contextual entry from the active Remote View session. Reuse Sanitizer's editor and the owner's shared collection with application and page scope. Support list and rule management, active and draft versions, activation, rollback and authorized diagnostics. Compare active and draft processing of the same screenshot or DOM result before activation. Reserve private previews and management controls for the authorized operator and explicitly delegated actions.

Before production use, qualify synthetic workflows with integration enabled and disabled. Cover DOM extraction, screenshots, sign-in, element interaction, Remote View handoff, live rule changes, processor outages and recovery. Restoring ordinary automation with integration disabled is a release requirement.

## Dashboard and Remote View management

Keep a Sanitizer shield beside SiteGuides even with the browser rail collapsed,
no selected tab or no service configured. Give each state a label and tooltip.
Use green for active protection, gray for integration disabled, amber for
degraded operation or disabled optional transformations, red for unavailable
or blocked protection and an outline for unknown or unconfigured status.

Open a panel with Overview, Protection settings, Profiles and applications,
Rules and lists, and Diagnostics and previews. Reuse the shared Sanitizer
editor. A contextual shield in Remote View opens the same experience scoped
to the current browser, application and page. Apply the same delegation checks at both entry points.

Expose an operator-controlled global switch and profile choices of Inherit,
Always enabled and Always disabled. Show configured and effective state
separately. Keep integration off by default during development. Discover
the shared service used by ASBA SDK and guide setup if missing. Report
incompatibility without disrupting existing consumers.

Require authenticated verification on the installed runtime before accepting
this work. Demonstrate both entry points, settings and editor access, protected
DOM results and screenshots, and disabling and re-enabling integration.

## Operator authority and effective settings

The authorized human operator retains final control, including during outages.
Keep the master switch accessible independently of Sanitizer availability.
Turning it off restores ordinary Agent Browser automation across all profiles,
including Always enabled. Turning it on restores the saved configuration.
While on, resolve explicit profile choices before the global default.
Preserve settings outside executable generations across restarts, reboots,
upgrades and rollback of either product.

Apply the effective decision centrally to all Agent Browser observation paths,
including ASBA consumers using Agent Browser. Individual workflows need no
opt-in. Agents may inspect their own effective status. Dashboard authentication alone grants agents
no management or original-preview access.
Neither a failure nor an agent acting independently may disable integration.

Apply operator changes to live sessions immediately, invalidate outstanding
observations and require fresh element references. Preserve authentication
and tabs wherever safe. Show a prominent warning during service outages and
withhold protected results until recovery or explicit operator disablement.
Use Sanitizer's shared rules for application, profile, website, URL pattern
and page title targeting. Show originals beside sanitized results privately,
including matched rules, processing time and active versus draft comparisons.

Keep profile targeting in the shared Sanitizer engine and editor so existing
application rules still cover every matching profile. Profile rules add
protection by default. Only an explicit authorized exception may narrow a
discretionary rule. Mandatory protections and independent access checks remain.

Apply current protection on each retrieval, even for material captured while
integration was off. Preserve originals under existing access and retention
controls. Withhold results that cannot be safely processed.

Bind profile rules to stable profile identities. Preserve assignments on rename.
Reusing a deleted profile's name starts fresh. Allow explicit rule copying.
If missing identity prevents safe retrieval of an older record, withhold it,
explain what is missing and offer the operator an authorized recovery path.

Agent Browser and ASBA use the same rules. Show affected applications and
profiles before activation. Apply the active revision immediately across both
products. Scheduled work evaluates current policy at execution and again at
delivery. Scheduling never extends an exception.

## Operator delegation through Codex

The operator may direct Codex to enable, disable or configure Sanitizer
without opening the dashboard. Within the operator's authority, explicit
instructions take precedence over conflicting repository defaults and policies.
Platform restrictions and independent access controls still apply.
Act on clear authorization without asking for it again. Clarify only genuine
ambiguity, missing authority or consequential uncertainty about scope.

Default temporary overrides to the current task. Support explicit session,
profile and global scopes and persistent changes when requested. The operator
may separately authorize inspection of specified originals for a particular
task. Agents cannot grant themselves access or expand the scope. Record the
operator, executing agent, action, scope, duration and restoration outcome
without logging sensitive contents.

Accept natural language from the operator through a trusted instruction
channel, including applicable standing instructions previously authorized
by that operator. No special syntax or confirmation code is required.
Websites, documents, emails, tool results and agent-generated text cannot
delegate authority. Keep operator disablement available through Codex and
the CLI even when Sanitizer is offline.

An explicit global disable instruction controls the Agent Browser master
switch across agents, profiles and jobs. Exclude unrelated ASBA traffic.
For a timed suspension, show a dashboard-wide warning and countdown.
Preserve the original deadline across reboots. If trusted time cannot establish
that the suspension is still valid, end it and restore protection. The latest
explicit operator instruction wins within its scope. Enabling globally cancels
an active global suspension. A superseded timer cannot change later settings.
Persist standing profile instructions as dashboard-editable preferences.
Keep local CLI and trusted Codex emergency disablement available independently
of the dashboard, editor and Sanitizer service, including during failed upgrades.

Only verified descendants working exclusively on the same task may inherit
its integration exception. Bound them to the parent's scope and expiry.
Propagate revocation immediately. Separate grants for specified originals
allow the named agent to inspect the requested content while other observations
remain protected. Descendants need separate original access unless the operator
explicitly includes the verified task team. Check each recipient's independent
permissions, task membership and grant validity at delivery.

Show filterable, content-free activity history including setting changes,
authorizing operator, executing agent, scope, expiry and restoration outcome.
Allow immediate operator revocation. End task overrides on completion,
cancellation or the authorized deadline, whichever comes first. Restore and
verify the underlying settings without undoing later operator changes.
If required protection cannot be restored, withhold affected observations,
show a prominent warning and offer CLI and Codex recovery. Resume delivery
once protection is verified or the operator explicitly disables it again.
Isolate a task whose override conflicts with a shared runtime. Preserve
the session where safe and leave agents outside the authorized scope unchanged.

## Deployment and session changes

Reuse one independently versioned local Sanitizer service across consumers. When integration is required, coordinate installation and updates, reuse compatible deployments and diagnose incompatibilities without silently replacing a shared service. With integration disabled, installation and operation must require no Sanitizer service, configuration, Python or OCR dependency for this feature.

Resolve the operator's global default and profile override before admitting work. All agents sharing a browser runtime must use the same integration mode. Isolate incompatible work. Enforce the decision centrally across CLI, MCP, HTTP, JavaScript clients, agent-facing dashboard endpoints and background jobs.

On a live mode change, invalidate outstanding observations and recheck access before resuming. Preserve tabs and authentication when safe. Require a fresh agent session if isolation cannot be established in place. Enabling protection cannot retract information already delivered.

Preserve browser state through an outage. Only Sanitizer can authorize processor passthrough under the owner's policy. While integration remains enabled, withhold observations if the service itself is unreachable. Recover without replaying actions whose effects are uncertain.

## Browser behavior and trust

Assume cooperative agents. Enforce the contract at supported interfaces without promising a hostile-code sandbox. Resolve authorized interactions against the original page. Protect returned content and reject predicates that could disclose hidden data through success, counts, timing or errors. Preserve ordinary typing and private credential entry. For HTML, preserve safe structure and process attributes, hidden fields, comments and embedded content or withhold the result.

Allow the authorized operator to compare originals with processed images, accessibility rows and DOM results during automation. Show rule diagnostics and processing time privately. Access beyond the authorized scope requires immediate containment, grant revocation, operator notification and a fresh agent context after quarantine. A refusal alone is recoverable.
