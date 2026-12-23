"""Synthetic development CLI latency and rollback checks. No owner data."""

import base64
import json
import threading
from concurrent.futures import ThreadPoolExecutor

from administrator_time_observation import observation
from gateway import Policy
from test_protected import fixture
from test_workflow import invoke


def elapsed(start, finish):
    assert (
        start["epoch"] == finish["epoch"]
        and start["frequencyHz"] == finish["frequencyHz"]
    )
    delta = int(finish["counter"]) - int(start["counter"])
    assert delta >= 0
    rate = max(start["ratePpm"], finish["ratePpm"]) / 1e6
    return round((delta + 1) * 1000 / int(start["frequencyHz"]) / (1 - rate), 3)


def clock():
    reading = observation()
    return (
        int(reading["earliestUtcNs"]) / 1e9 - 0.000002,
        int(reading["latestUtcNs"]) / 1e9 + 0.000002,
    )


def sample_on_tab(enabled, count, barrier=None):
    with fixture(clock=clock) as (session, page, broker):
        page.locator("button").evaluate("(b)=>b.style.font='bold 48px Arial'")
        host = session.host

        def ordinary(args):
            if args == ["snapshot"]:
                return [
                    {
                        "name": page.locator("button").inner_text(),
                        "ref": "@fixture",
                        "role": "button",
                    }
                ]
            if args == ["get", "text", "@fixture"]:
                return page.locator("button").inner_text()
            if args == ["click", "@fixture"]:
                page.locator("button").click()
                return {"clicked": True}
            if args == ["screenshot"]:
                return {"jpeg": base64.b64encode(page.screenshot(type="jpeg")).decode()}
            if args == ["eval", "6*7"]:
                return page.evaluate("6*7")
            raise ValueError()

        session.ordinary = ordinary
        if not enabled:
            session.configure(Policy(False))
        results = []

        def client(cli):
            assert cli("sanitizer", "status")["enabled"] == enabled
            if barrier:
                barrier.wait(timeout=60)
            expected = "Customer" if enabled else "MarkerABC"
            for i in range(count):
                t0 = observation()
                rows = cli("snapshot")
                t1 = observation()
                button = next(r for r in rows if r["role"] == "button")
                assert button["name"] == expected
                assert cli("get", "text", button["ref"]) == expected
                t2 = observation()
                assert cli("screenshot")["jpeg"]
                t3 = observation()
                assert cli("click", button["ref"])["clicked"]
                t4 = observation()
                sample = {
                    "snapshot": elapsed(t0, t1),
                    "dom": elapsed(t1, t2),
                    "image": elapsed(t2, t3),
                    "click": elapsed(t3, t4),
                    "workflow": elapsed(t0, t4),
                }
                results.append(sample)
                print(
                    json.dumps(
                        {
                            "enabled": enabled,
                            "parallel": bool(barrier),
                            "sample": sample,
                        }
                    ),
                    flush=True,
                )
            session.configure(Policy(False))
            assert cli("eval", "6*7") == 42
            session.configure(Policy(True), host)
            assert cli("sanitizer", "status")["connected"]

        invoke(session, client)
        assert page.evaluate("window.calls") == count
        assert not broker.pending
        return results


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("qualification requires assertions")
    for enabled in (False, True):
        sample_on_tab(enabled, 3)
    for enabled in (False, True):
        barrier = threading.Barrier(2)
        with ThreadPoolExecutor(max_workers=2) as pool:
            list(
                pool.map(
                    lambda _, mode=enabled, sync=barrier: sample_on_tab(mode, 2, sync),
                    range(2),
                )
            )
