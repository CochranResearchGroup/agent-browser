"""Run the same selection workload at the paired native fixture's authenticated dashboard."""
import json
import os
from pathlib import Path
import sqlite3
import sys
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from known_desktop_dashboard_performance import DashboardSelections

if __name__ == '__main__':
    fixture = json.load(sys.stdin)
    database = Path(fixture['home']) / 'service/runtime.sqlite3'
    with sqlite3.connect(database) as db:
        state = json.loads(db.execute(
            "select json from state_documents where kind='browser_session_state'"
        ).fetchone()[0])
    first = fixture['tasks'][0]
    desktop = state['browsers'][first['browserId']]['desktop']['desktop_id']
    benchmark = DashboardSelections({'assignment': {'desktopId': desktop}}, None)

    def select(command):
        command["params"]["focusTiming"] = True
        request = Request('http://127.0.0.1:55447/api/service/request',
                          data=json.dumps(command).encode(), headers={
                              'Content-Type': 'application/json', 'Cookie': fixture['cookie']})
        try:
            with urlopen(request, timeout=60) as response:
                result = json.load(response)
        except HTTPError as error:
            failure = json.load(error)
            raise AssertionError((error.code, failure.get('code'), failure.get('error'))) from error
        assert result.get('success'), result.get('error')
        data = result['data']
        for field in ('dashboardStagesMs', 'dashboardSignerStagesMs'):
            if field in result:
                data[field] = result[field]
        return data

    if sys.argv[1:] == ['--connected']:
        for task in fixture['tasks']:
            select(dict(action='view_focus', browserId=task['browserId'],
                        sessionName=state['sessions'][task['taskId']]['name'],
                        serviceName='agent-browser-dashboard', agentName='operator',
                        taskName='Focus selected desktop tab',
                        params=dict(targetId=state['tabs'][task['tabId']]['targetId'],
                                    displayAllocationId=desktop, maximize=True,
                                    operatorFocus=True, existingDesktopSelection=True)))
        sys.exit(0)

    # The paired provider pins this helper to its supported StableTime client.
    helper = Path(os.environ['AGENT_BROWSER_SMOKE_TIME_OBSERVER']).resolve(strict=True)
    sys.path.insert(0, str(helper.parent))
    from administrator_time_observation import observation
    from managed_verification_latency import bound_ms
    benchmark.measure(database, fixture['tasks'], select, observation, bound_ms)
