# Architecture

Agent Browser owns browser launch, automation, profile and session continuity,
and the integration that locates its owned browser desktop. Remote View owns
desktop operation and the native human viewer. Keep that seam explicit;
integration work must not grow a second viewer or access layer.

This is a Rust workspace. The `agent-browser` binary package lives in `cli/`,
and the focused `agent-browser-cdp` library package owns the CDP websocket
transport, command lifecycle, and protocol types under
`crates/agent-browser-cdp/`. The `agent-browser-lease-authority` library package
owns lease claims, fencing, signing and verification, the protected protocol
and durable store, custody, and pure principal and profile-identity mechanics
under `crates/agent-browser-lease-authority/`. Service State joins and browser
or runtime-owner orchestration remain CLI adapters. The
`agent-browser-desktop-services` library package owns provider-neutral desktop
transaction contracts, deterministic event sequencing, and process-local
route coordination. Service State, durable filesystem, capture, locator, and
platform-input implementations remain CLI adapters. Browser process launch,
Chrome and Lightpanda selection, `BrowserManager`, the automation daemon,
snapshots, and state remain in `cli/src/native/`. The `--engine` flag selects
Chrome vs Lightpanda. Managed Chromium launches use Stock Google Chrome or
configured Chromium StealthCDP. The `install` command checks browser readiness
and can install Linux dependencies. Chrome for Testing is unsupported.
