# Protect agent observations across the browser session

Filtering screenshots alone leaves the same information available through DOM reads and other browser channels. In a protected session, Agent Browser will route ordinary snapshots, screenshots and browser-mediated DOM results through the independent Sanitizer service and block any agent channel that cannot enforce protection. Sanitizer owns private rules, transformations and restricted delivery, while Remote View preserves the authenticated human's original desktop.

Start with opt-in qualification. Once compatibility and reliability are established, require protection for new sessions by default and reserve opting out for the operator.

## Automation and compatibility

Preserve supported DOM structure and types where safe. Treat page-derived keys and attributes as content. Keep element references usable for actions without revealing concealed values. Restrict arbitrary JavaScript in protected sessions and provide reviewed DOM operations. During development the operator must be able to disable the integration and recover existing automation, including arbitrary evaluation. A failed protected operation must never trigger that switch.

Apply the same protection to metadata, console and network output, errors, downloads, artifacts, diagnostics and history on retrieval. Withhold unsupported results. Respect Sanitizer's owner-controlled settings, including explicit processor outage policy, mandatory masks and validation. Agents cannot relax these settings. Activation or rollback invalidates pending observations and governs the next read on the same tab without restarting the browser.

Use ASBA SDK as the reference for observation delivery and operator experience. Keep rule management under Sanitizer's authority.

## Operator controls and qualification

Separate the operator's integration switch from Sanitizer's protection settings. With integration disabled, ordinary automation must work without Sanitizer. Across operator surfaces distinguish integration disabled, protected, optional transformations disabled, outage blocked and owner-authorized outage passthrough. Show connectivity and the last successful protected delivery separately.

Provide a dashboard Sanitizer section and a contextual entry from the active Remote View session. Reuse Sanitizer's editor and the owner's shared collection with application and page scope. Support list and rule management, active and draft versions, activation, rollback and authorized diagnostics. Compare active and draft processing of the same screenshot or DOM result before activation. Keep private previews and management controls exclusive to the authorized human.

Before production use, qualify synthetic workflows with integration enabled and disabled. Cover DOM extraction, screenshots, sign-in, element interaction, Remote View handoff, live rule changes, processor outages and recovery. Restoring ordinary automation with integration disabled is a release requirement.

## Deployment and session changes

Reuse one independently versioned local Sanitizer service across consumers. When integration is required, coordinate installation and updates, reuse compatible deployments and diagnose incompatibilities without silently replacing a shared service. With integration disabled, installation and operation must require no Sanitizer service, configuration, Python or OCR dependency for this feature.

Resolve the operator's global default and profile override before admitting work. All agents sharing a browser runtime must use the same integration mode. Isolate incompatible work. Enforce the decision centrally across CLI, MCP, HTTP, JavaScript clients, agent-facing dashboard endpoints and background jobs.

On a live mode change, invalidate outstanding observations and recheck access before resuming. Preserve tabs and authentication when safe. Require a fresh agent session if isolation cannot be established in place. Enabling protection cannot retract information already delivered.

Preserve browser state through an outage. Only Sanitizer can authorize processor passthrough under the owner's policy. If the service itself is unreachable, withhold observations until delivery is available again. Recover without replaying actions whose effects are uncertain.

## Browser behavior and trust

Assume cooperative agents. Enforce the contract at supported interfaces without promising a hostile-code sandbox. Resolve authorized interactions against the original page. Protect returned content and reject predicates that could disclose hidden data through success, counts, timing or errors. Preserve ordinary typing and private credential entry. For HTML, preserve safe structure and process attributes, hidden fields, comments and embedded content or withhold the result.

Allow the authorized operator to compare originals with processed images, accessibility rows and DOM results during automation. Show rule diagnostics and processing time privately. Never grant agents access to those previews. Actual exposure requires immediate containment, grant revocation, operator notification and a fresh agent context after quarantine. A refusal alone is recoverable.
