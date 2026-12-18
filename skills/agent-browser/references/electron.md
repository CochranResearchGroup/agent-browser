# Inspect an Electron application

Use this path for a desktop renderer that needs direct inspection. Prefer
the application's supported integration when it covers the task. Route Slack
requests through Slack Receipts.

1. Confirm the app, permitted window and ownership of a dedicated test
   instance. Use an explicitly supplied loopback debugging endpoint. If
   none exists, request an authorized test launch. Never quit or relaunch
   someone's running app or expose its debugging port to the network.
2. For example, if port 9222 belongs to that instance, run
   `agent-browser --cdp 9222 snapshot -i` on a safe test screen. Verify
   the intended renderer and account before acting. Stop if ambiguous.
3. Keep the same endpoint on subsequent commands. Refresh references after
   navigation. Verify the expected state in the renderer. Native dialogs
   may require a human. Do not assume the app is a managed browser task.
4. Leave the app running unless its shutdown is explicitly in scope.
