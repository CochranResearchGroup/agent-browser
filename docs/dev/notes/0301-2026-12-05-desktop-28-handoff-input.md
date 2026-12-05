# Desktop 28 input delay after a human handoff

Product lane: PL-BUGFIX
Disposition: accepted-evidence
Owning plan or work item: [Remote View #1054](https://github.com/CochranResearchGroup/remote-view/issues/1054)
Related lanes: PL-PLATFORM

## What reproduced

After 100 pointer movements on a disposable managed desktop with 6,172 lifecycle journal files, the installed Remote View gateway delivered a click to the native application after 23.09 seconds and a key after 23.45 seconds. The selective-input gateway processed readiness and journal checks for successive human events. The reproduction ran without an Agent Browser input command or callback. In the same workload, a Remote View candidate using the existing viewer connection delivered both events by 32 ms over WebSocket and by 579 ms over forced HTTP fallback. Those measurements describe the disposable receiver. Production adoption and Agent Browser implementation conformance require separate evidence. [Provider reproduction and candidate](https://github.com/CochranResearchGroup/remote-view/pull/1058)

## What Agent Browser owns

Agent Browser resolves the human handoff to the intended desktop. An authenticated HTTP 503 reported during that resolution is a separate Agent Browser investigation. Once Remote View has authenticated the administrator and bound the viewer to the intended desktop instance, human clicks and typing must work even if Agent Browser becomes unavailable. This applies in CDP-backed and CDP-free modes. Observation and status polling must leave the viewer’s eye alone. They must never rebind human input, replay a takeover or prompt for an override. Remote View owns transport monitoring, instance validation and native input delivery. [Handoff contract](https://github.com/CochranResearchGroup/remote-view/issues/1055#issuecomment-7438935776) · [503 and reused-desktop report](https://github.com/CochranResearchGroup/remote-view/issues/1057#issuecomment-7438936564)

The eye controls View Only for one viewer. The green arrow controls automation input for the desktop instance. If an API or MCP input request is blocked, report the rejection and discard the action. Continue observation. On the operator’s instruction, an agent can explicitly re-enable automation while blocked. Reconnect and rejected actions leave the flag unchanged. Re-enable admits fresh commands. [Automation contract](https://github.com/CochranResearchGroup/remote-view/issues/1056)

## Cross-repository acceptance

Resolve a handoff to a reused desktop with an older administrator ownership record and zero viewer claims. Withhold the Agent Browser callback after Remote View binds the viewer and before the first human input. Keep it unavailable through reconnect. With automation blocked, keep one viewer interactive and another View Only through several polls and a reconnect. Expect zero Agent Browser ownership checks or human-input rebindings. Remote View verifies that after 100 pointer moves the first click and key each land exactly once within one second of the respective browser action, over both supported transports. For each click and key, make the native receiver visibly change and require its corresponding viewer paint within one second of the original browser action on each transport. Record native delivery and viewer paint separately so a delayed frame can be distinguished from a delayed input. An inconclusive status read must preserve a working connection. Confirmed desktop replacement must close the old connection and prevent replay into the new instance. [Integrated acceptance ticket](https://github.com/CochranResearchGroup/remote-view/issues/1057)

For Agent Browser acceptance, exercise all four combinations of the viewer’s eye and the desktop’s green arrow through the ordinary agent input interface. With automation enabled, send a fresh agent action in each eye state and verify its native effect. With automation disabled, verify the rejection is reported, observation continues, and the action has no native effect. Have the human instruct the agent to disable and then re-enable automation on their behalf. Verify the requested state each time, including re-enable while blocked. Only a fresh action after re-enable should reach the application. Verify each viewer retains its chosen eye state throughout.

With the arrow off, ask the agent to “click Continue.” Verify it reports the block, leaves the arrow off, and delivers zero clicks. Then ask it to “turn agent input back on and click Continue.” Verify it enables automation before sending one fresh click and the application receives exactly one click in total. These phrases illustrate the human’s intent. Equivalent instructions carry the same authority.
