# Hosted Native reconnect after helper loss

Product lane: PL-BUGFIX
Disposition: active-input
Owning work item: CochranResearchGroup/auth-receipts#720
Dependency: CochranResearchGroup/auth-receipts#715, Agent Browser source
`a62a5c8b5aa02d52d96799bf836cdf9ff957ae4a`

The public `browser_reconnect` tool retains the original hosted task across a
facade change. The fixture starts with a lost acknowledgement in the Native
input journal and a live original dispatcher. An
observed replacement desktop generation leaves the original task in
`rebind_required`. Native input, browser reopen, and rebind stay held. Once
the original desktop generation is observed again, reconnect preserves the
browser, profile, tab, and task. Native input still waits for reconciliation.

The public `browser_control reconcile` operation waits for the original
dispatcher to exit and rejects a response from a different target. After it
observes the exact original, the current control
epoch remains fenced and a new, harmless Native move reaches the synthetic
desktop input boundary once. `browser_command task_operation` continues to
report the original effect as uncertain, its site outcome as unverified,
and its replay as disallowed.

## Qualification boundary

`auth720_public_hosted_native_reconnect_reconciles_the_original_before_input`
exercises the real MCP facade, hosted reconnect decision, control guard,
SQLite receipts, process identity, and Native window/input adapter. The
desktop inventory, current CDP page response, and physical input endpoint
are synthetic. The fixture models a fresh facade and recorded dispatcher
exit. It uses no installed application or real provider.

The standalone CDP-free URL path can return the requested URL with
`urlObserved: false`. That only gives retained-context metadata. Exact
website-target reconciliation on that route needs separate evidence.
Installed Agent Browser and Auth consumer recovery, actual Remote View
transport restart, and authorized provider acceptance remain open.
