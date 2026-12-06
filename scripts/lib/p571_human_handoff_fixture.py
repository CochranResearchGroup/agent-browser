"""Real MCP/browser custody with synthetic Native provider transport.

The viewer/gateway input epoch is separately exercised in Remote View. This
fixture proves producer intent, exact retained identity, pause and owner return.
"""
import http.client
import json
import select
import socket
import subprocess
import time
from pathlib import Path


def run_human_handoff_fixture(env, artifacts, sockets, spawn, cli, log):
    # The host is already running. The dashboard and MCP are its clients.
    env = {k: v for k, v in env.items() if k != 'AGENT_BROWSER_RUNTIME_HOST_PROCESS'}
    env['AGENT_BROWSER_PUBLIC_ORIGIN'] = 'https://p571.synthetic.invalid'
    # Private Native callbacks are served by the dashboard backend, independently
    # of the runtime's viewer stream transport.
    with socket.socket() as reservation:
        reservation.bind(('127.0.0.1', 0))
        owner_port = reservation.getsockname()[1]
    backend = spawn([cli], task_env={**env, 'AGENT_BROWSER_DASHBOARD':'1',
        'AGENT_BROWSER_DASHBOARD_BACKEND_ONLY':'1', 'AGENT_BROWSER_DASHBOARD_PORT':str(owner_port)},
        stdout=log, stderr=log)
    (artifacts/'managed-dashboard-address.json').write_text(json.dumps({'port':owner_port})+'\n')
    deadline = time.monotonic()+60
    while True:
        assert backend.poll() is None, 'private callback backend exited'
        probe = http.client.HTTPConnection('127.0.0.1', owner_port, timeout=2)
        try:
            probe.request('GET', '/api/runtime/manifest')
            response = probe.getresponse()
            response.read()
            if response.status == 200:
                break
        except (ConnectionError, TimeoutError):
            pass
        finally:
            probe.close()
        assert time.monotonic() < deadline, 'private callback backend readiness deadline'
        time.sleep(0.025)

    client = spawn([cli, 'mcp', 'serve'], task_env=env, stdin=subprocess.PIPE,
                   stdout=subprocess.PIPE, stderr=log, bufsize=0)
    sequence = 0

    def rpc(method, params):
        nonlocal sequence
        sequence += 1
        client.stdin.write((json.dumps({'jsonrpc':'2.0','id':sequence,'method':method,'params':params})+'\n').encode())
        client.stdin.flush()
        deadline = time.monotonic()+60
        while True:
            assert client.poll() is None, 'MCP source exited before reply'
            assert select.select([client.stdout], [], [], max(0, deadline-time.monotonic()))[0], 'MCP reply deadline'
            line = client.stdout.readline()
            assert line, 'MCP source ended its response stream'
            reply = json.loads(line)
            if reply.get('id') == sequence:
                return reply

    def call(name, args, success=True):
        reply = rpc('tools/call', {'name':name,'arguments':args})
        if 'error' in reply:
            assert not success, reply
            return reply
        result = reply['result']
        payload = json.loads(next(block['text'] for block in result['content'] if block['type']=='text'))
        assert payload['success'] is success, payload
        return payload.get('data', payload) if success else payload

    def owner(handoff, choice='inspect_control', authenticated=True):
        connection = http.client.HTTPConnection('127.0.0.1',owner_port,timeout=20)
        headers = {'Content-Type':'application/json','X-Remote-View-Operator':'synthetic-nonadmin'}
        if authenticated:
            headers['Authorization']='Bearer '+Path(env['AGENT_BROWSER_NATIVE_HANDOFF_TOKEN_FILE']).read_text().strip()
        body = {'slot':1,'generation':19,'choice':choice}
        if choice == 'return_handoff':
            body['operationId']='synthetic-return-'+handoff
        try:
            connection.request('POST',f'/api/native-remote-view/{handoff}/mode',json.dumps(body),headers)
            response = connection.getresponse()
            data = response.read()
            if not authenticated:
                assert response.status == 403
                return
            assert response.status == 200, (response.status, data.decode())
            reply = json.loads(data)
            assert reply['success'], reply
            return reply['data']['nativeControlTarget']
        finally:
            connection.close()

    rpc('initialize', {'protocolVersion':'2025-06-18','capabilities':{},'clientInfo':{'name':'synthetic-human-handoff','version':'1'}})
    client.stdin.write((json.dumps({'jsonrpc':'2.0','method':'notifications/initialized'})+'\n').encode())
    client.stdin.flush()
    task = call('browser_open', {'profile':'handoff-fixture','profileMode':'persistent','taskKey':'human-help',
        'serviceName':'HumanHandoffFixture','agentName':'SourceRegression','taskName':'Manual assistance',
        'url':'data:text/html,<title>Human handoff fixture</title><input id="draft" aria-label="Draft"><button id="continue" onclick="this.textContent=String(Number(this.dataset.clicks||0)+1);this.dataset.clicks=this.textContent">Continue</button>'})
    # Keep a peer in this same private browser and verify scoped close. The
    # outer OS-session fixture owns and tears down the entire private browser.
    peer = call('browser_open', {'profile':'handoff-fixture','profileMode':'persistent','taskKey':'peer',
        'serviceName':'HumanHandoffFixture','agentName':'SourceRegression','taskName':'Peer preservation',
        'url':'data:text/html,<title>Peer</title>Unchanged peer'})
    assert peer['browserId'] == task['browserId']
    call('browser_fill', {'taskId':task['taskId'],'selector':'#draft','value':'Original draft'})
    def arrow(operation):
        return call('browser_control', {'taskId':task['taskId'], 'operation':operation})['automationInputEnabled']

    def received_clicks():
        label = call('browser_command', {'taskId':task['taskId'], 'action':'gettext',
                                        'params':{'selector':'#continue'}})['text']
        return 0 if label == 'Continue' else int(label)

    def click():
        return {'taskId':task['taskId'], 'selector':'#continue'}

    cases = []
    clicks = 0
    for enabled in [False, True]:
        assert arrow('enable_automation' if enabled else 'block_automation') is enabled
        for eye in ['view', 'interactive']:
            handoff = call('browser_handoff', {'taskId':task['taskId'], 'interaction':eye})
            assert handoff['operatorVisible']['state'] == 'ready'
            assert handoff['interaction']['automationPaused'] is (not enabled)
            assert handoff['interaction']['automationInputEnabled'] is enabled
            if eye == 'view':
                passive = handoff
            for stage in ['creation', 'navigation', 'reconnect']:
                if stage != 'creation':
                    owner(handoff['handoffId'], authenticated=False)
                    owner(handoff['handoffId'])
                assert arrow('automation_status') is enabled
                if enabled:
                    call('browser_click', click())
                    clicks += 1
                else:
                    rejected = call('browser_click', click(), success=False)
                    assert 'automation_input_blocked' in json.dumps(rejected), rejected
                    assert rejected['data']['taskOperation']['effectStatus'] == 'no_effect', rejected
                assert received_clicks() == clicks, (eye, enabled, stage, clicks)
                cases.append({'eye':eye, 'enabled':enabled, 'stage':stage})
    assert clicks == received_clicks() == 6
    continued = call('browser_continue', {'taskId':task['taskId']})
    for key in ['taskId','browserId','profileId','tabId']:
        assert continued[key] == task[key], key
    assert 'Original draft' in json.dumps(call('browser_snapshot', {'taskId':task['taskId']}))
    call('browser_fill', {'taskId':task['taskId'],'selector':'#draft','value':'Automation resumed'})
    assert 'Automation resumed' in json.dumps(call('browser_snapshot', {'taskId':task['taskId']}))
    call('browser_close', {'taskId':task['taskId']})
    assert 'Unchanged peer' in json.dumps(call('browser_snapshot', {'taskId':peer['taskId']}))
    client.stdin.close()
    client.wait(timeout=10)
    (artifacts/'human-handoff-evidence.json').write_text(json.dumps({
        'task':task,'handoff':handoff,'passive':passive,'continued':continued,
        'sameTarget':True,'eyeArrowCases':cases,'unauthenticatedDenied':True,
        'scope':'Real MCP and owned browser; synthetic Native provider; Native input epoch covered by companion gateway/browser tests'
    }, indent=2)+'\n')
    log.write('runtime-host-workflow: passed human-handoff\n')
    log.flush()
