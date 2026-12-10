"""Time authenticated existing-desktop selections on an isolated native provider."""
import json
import math
import os
import sqlite3
import time

from profile_duplicate_public import main


def add_history(state):
    """Synthetic proportions approximate the historical production snapshot."""
    navigation = state.setdefault('navigationHistory', [])
    operations = state.setdefault('taskOperations', {})
    links = state.setdefault('remoteViewTabHandoffs', {})
    # Keep the size comparison stable while the real TTL worker runs. Use the
    # current fixture session's origin so seeded rows have a realistic age.
    origin_ms = max(session['createdAtMs'] for session in state['sessions'].values())
    for sequence in range(1200):
        session = f'closed-session-{sequence}'
        tab = f'closed-tab-{sequence}'
        links[f'closed-link-{sequence}'] = dict(
            id=f'closed-link-{sequence}', sessionId=session, tabId=tab,
            targetExpired=True, createdAtMs=origin_ms, resume=dict(sessionName=session,
            profileId='fixture', url='https://fixture.invalid/' + 'a' * 512))
        for visit in range(3):
            navigation.append(dict(profileId='fixture', sessionId=session, browserId='closed',
                                   tabId=tab, targetId=tab, visitedAtMs=origin_ms - visit,
                                   url='https://fixture.invalid/' + 'b' * 335))
        receipts = {}
        for index in range(12):
            key = f'request-{index}'
            receipts[key] = dict(requestId=key, taskId=session, profileId='fixture',
                                 browserId='closed', tabId=tab, targetId=tab, processPid=1,
                                 controlEpoch=1, action='click', fingerprint='a' * 64,
                                 state='owner_acknowledged', createdAtMs=origin_ms - 1, completedAtMs=origin_ms,
                                 evidenceReferences=dict(receipt='c' * 128))
        operations[session] = receipts


class DashboardSelections:
    def __init__(self, original, replacement):
        self.desktop = original['assignment']['desktopId']
        self.inventory_blocked = False
        self.maintenance_inventory_requests = 0
        self.inventory_requests = 0
        self.started = None
        self.provider_events = []
        self.receipt = None

    def respond(self, handler, envelope, selected):
        operation = envelope['request']['operation']
        if self.started is not None:
            self.provider_events.append((operation, (time.perf_counter_ns() - self.started) / 1_000_000))
        if self.inventory_blocked and operation == 'inventory':
            if handler.headers.get("x-agent-browser-operation") == "pool-maintenance":
                self.maintenance_inventory_requests += 1
            else:
                self.inventory_requests += 1
            handler.send_response(503)
            handler.end_headers()
            return True
        return False

    def exercise(self, root, request, rpc, call, restart_owner, browsers, get_requests):
        tasks = [call('browser_open', dict(request, taskKey=key)) for key in ('task-a', 'task-b')]
        db_path = root / '.agent-browser/service/runtime.sqlite3'
        call('dashboard_ready', {})
        self.inventory_blocked = True
        results = self.measure(db_path, tasks, lambda request: call('dashboard_service_request', request))
        assert self.inventory_requests == 0, self.inventory_requests
        self.receipt = dict(workloads=results, poolInventoryRequests=self.inventory_requests,
                            maintenanceInventoryRequests=self.maintenance_inventory_requests)

    def measure(self, db_path, tasks, select, observe_time=None, bound_ms=None):
        results = {}
        for workload in ('small', 'historical'):
            with sqlite3.connect(db_path) as db:
                state = json.loads(db.execute(
                    "select json from state_documents where kind='browser_session_state'"
                ).fetchone()[0])
                if workload == 'historical':
                    add_history(state)
                    db.execute("update state_documents set json=? where kind='browser_session_state'",
                               (json.dumps(state, separators=(',', ':')),))
            def history_shape():
                with sqlite3.connect(db_path) as db:
                    return db.execute(
                        "select coalesce(json_array_length(s.json,'$.navigationHistory'),0), "
                        "(select count(*) from json_each(s.json,'$.taskOperations')), "
                        "length(cast(s.json as blob)) from state_documents as s "
                        "where kind='browser_session_state'"
                    ).fetchone()
            navigation_before, operations_before, bytes_before = history_shape()
            if workload == 'historical':
                assert navigation_before >= 3600 and operations_before >= 1200
            requests = []
            for task in tasks:
                name = state['sessions'][task['taskId']]['name']
                target = state['tabs'][task['tabId']]['targetId']
                requests.append(dict(action='remote_view_open', browserId=task['browserId'],
                                     sessionName=name, serviceName='agent-browser-dashboard',
                                     agentName='operator', taskName='Select native browser task',
                                     jobTimeoutMs=10000, params=dict(targetId=target, maximize=True,
                                     operatorFocus=True, existingDesktopSelection=True,
                                     displayAllocationId=self.desktop, browserId=task['browserId'],
                                     sessionName=name)))
            owner_timings = []
            qualified_upper_ms = []
            elapsed = []
            load_before = os.getloadavg()[0]
            slowest_ms = 0
            slowest_events = []
            for selected in (0, 1, 0) * 7:
                self.provider_events = []
                before = observe_time() if observe_time else None
                start = self.started = time.perf_counter_ns()
                response = select(requests[selected])
                elapsed.append((time.perf_counter_ns() - start) / 1_000_000)
                self.started = None
                if before is not None:
                    after = observe_time()
                    qualified_upper_ms.append(bound_ms(before, after))
                owner_timings.append({**response.get('selectionDiagnostics', {}),
                                      'dashboardStagesMs': response.get('dashboardStagesMs'),
                                      'dashboardSignerStagesMs': response.get('dashboardSignerStagesMs'),
                                      'stagesMs': response.get('selectionStagesMs')})
                if elapsed[-1] > slowest_ms:
                    slowest_ms, slowest_events = elapsed[-1], self.provider_events
                assert response['operatorVisible']['state'] == 'ready', response
            p95 = sorted(elapsed)[math.ceil(.95 * len(elapsed)) - 1]
            reads = [timing.get('ownerSnapshotReads') for timing in owner_timings]
            navigation_after, operations_after, bytes_after = history_shape()
            assert navigation_after >= navigation_before and operations_after >= operations_before, (
                workload, 'history was reclaimed during selection measurements')
            results[workload] = dict(stateBytesBefore=bytes_before, stateBytesAfter=bytes_after,
                                     navigationRows=navigation_after, operationGroups=operations_after, p95Ms=p95, elapsedMs=elapsed, ownerSnapshotReads=reads,
                                     ownerTimings=owner_timings, slowestProviderTimelineMs=slowest_events,
                                     hostLoad=dict(cpuCount=os.cpu_count(), oneMinuteBefore=load_before,
                                                   oneMinuteAfter=os.getloadavg()[0]))
            if qualified_upper_ms:
                rank = math.ceil(.95 * len(qualified_upper_ms)) - 1
                results[workload]['stableTimeP95UpperMs'] = sorted(qualified_upper_ms)[rank]
            print(json.dumps({workload: results[workload]}), flush=True)
        assert all(sample['ownerSnapshotReads'] == [0] * 21 for sample in results.values()), results
        for sample in results.values():
            runtime_reads = [timing['stagesMs']['runtimeSnapshotReads'] for timing in sample['ownerTimings']]
            assert runtime_reads == [0] * len(sample['elapsedMs']), runtime_reads
        assert all(sample['p95Ms'] < 500 for sample in results.values()), results
        if observe_time:
            assert all(sample['stableTimeP95UpperMs'] < 500 for sample in results.values()), results
        return results


if __name__ == '__main__':
    main(scenario_factory=DashboardSelections, worker_script=__file__)
