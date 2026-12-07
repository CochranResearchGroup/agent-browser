"""Run the same selection workload at the paired native fixture's authenticated dashboard."""
import json
from pathlib import Path
import sqlite3
import sys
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
        request = Request('http://127.0.0.1:55447/api/service/request',
                          data=json.dumps(command).encode(), headers={
                              'Content-Type': 'application/json', 'Cookie': fixture['cookie']})
        with urlopen(request, timeout=60) as response:
            result = json.load(response)
        assert result.get('success'), result.get('error')
        return result['data']

    benchmark.measure(database, fixture['tasks'], select)
