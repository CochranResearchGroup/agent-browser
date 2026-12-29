#!/usr/bin/env python3
"""Offline protocol peer that exercises the pinned Codex App Server API."""
import json
import os
from pathlib import Path
import sys


def receive():
    frame = json.loads(sys.stdin.readline())
    encoded = json.dumps(frame)
    assert "delegation-id" not in encoded and "journal.sqlite" not in encoded
    assert "agent.sock" not in encoded
    return frame


def send(frame):
    print(json.dumps(frame), flush=True)


if sys.argv[1:5] == ["app-server", "generate-json-schema", "--experimental", "--out"]:
    schemas = Path(sys.argv[5]) / "v2"
    schemas.mkdir()
    (schemas / "ThreadStartParams.json").write_text(json.dumps(
        {"properties": {"isolatedDynamicTools": {"type": "boolean"}, "dynamicTools": {}}}))
    (schemas.parent / "DynamicToolCallParams.json").write_text(json.dumps(
        {"required": ["arguments", "threadId", "turnId", "tool"]}))
    sys.exit()

assert sys.argv[1:] == ["app-server", "--listen", "stdio://"]
assert not any(key.startswith("AGENT_BROWSER_SANITIZER_") for key in os.environ)
initialize = receive()
assert initialize["method"] == "initialize"
assert initialize["params"]["capabilities"]["experimentalApi"] is True
send({"id": initialize["id"], "result": {}})
assert receive()["method"] == "initialized"
start = receive()
assert start["method"] == "thread/start"
params = start["params"]
assert params["ephemeral"] and params["isolatedDynamicTools"]
assert params["baseInstructions"] and params["developerInstructions"]
assert params["environments"] == [] and "cwd" not in params
assert [tool["name"] for tool in params["dynamicTools"]] == ["sanitizer_status"]
send({"id": start["id"], "result": {"thread": {"id": "thread-synthetic"}}})
turn = receive()
assert turn["method"] == "turn/start" and turn["params"]["threadId"] == "thread-synthetic"
assert turn["params"]["input"][0]["text"] in {
    "Can you check the Sanitizer status?", "Show the effective Sanitizer status.",
}
assert turn["params"]["sandboxPolicy"] == {"type": "readOnly", "networkAccess": False}
send({"id": turn["id"], "result": {"turn": {"id": "turn-synthetic"}}})
tool = {"threadId": "thread-synthetic", "turnId": "turn-synthetic", "callId": "call",
        "tool": "sanitizer_status", "arguments": {}}
send({"id": 9, "method": "item/commandExecution/requestApproval", "params": {
    "threadId": "thread-synthetic", "turnId": "turn-synthetic",
}})
assert receive()["error"]["code"] == -32601
send({"id": 10, "method": "item/tool/call", "params": {**tool, "turnId": "other-turn"}})
assert not receive()["result"]["success"]
send({"id": 11, "method": "item/tool/call", "params": {**tool, "arguments": {"operator": "human"}}})
assert not receive()["result"]["success"]
send({"id": 12, "method": "item/tool/call", "params": tool})
result = receive()["result"]
assert result["success"] and json.loads(result["contentItems"][0]["text"])["authority"] == "delegated"
send({"id": 13, "method": "item/tool/call", "params": tool})
assert not receive()["result"]["success"]
send({"method": "turn/completed", "params": {
    "threadId": "thread-synthetic", "turn": {"id": "turn-synthetic", "status": "completed"},
}})
