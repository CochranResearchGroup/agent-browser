#!/usr/bin/python3
"""Run the browser handoff outage matrix with Remote View's disposable native fixture."""
import argparse
import json
import os
from pathlib import Path
import secrets
import signal
import subprocess
import sys

REPO = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('remote-view-repo', 'binary', 'agent-browser', 'chrome', 'vnc-binary', 'vnc-lib', 'results'):
        parser.add_argument('--' + name, type=Path, required=True)
    parser.add_argument('--display', type=int, required=True)
    parser.add_argument('--vnc-port', type=int, required=True)
    parser.add_argument('--subnet', required=True)
    parser.add_argument('--owner-port', type=int, default=55445)
    scenario = parser.add_mutually_exclusive_group()
    scenario.add_argument('--dashboard-selection', action='store_true')
    scenario.add_argument('--browser-picker', action='store_true', help='Launch installed Brave while saved profiles are delayed and verify native input')
    scenario.add_argument('--handoff-admission', action='store_true', help='Verify exact-task admission recovery and retain original unknown input')
    scenario.add_argument('--matched-input', action='store_true', help='Measure direct and managed windows on the same connected native viewer')
    args = parser.parse_args()
    if args.matched_input and args.dashboard_selection:
        parser.error('--matched-input and --dashboard-selection select separate workflows')
    args.results = args.results.resolve()
    args.results.mkdir(mode=0o700, exist_ok=False)
    tests = args.remote_view_repo.resolve() / 'tests'
    sys.path.insert(0, str(tests))
    from service_handoff_recovery import Fixture, run

    class PairedFixture(Fixture):
        application = 'fixture'
        consumer_capabilities = ('inventory', 'acquire', 'release', 'observe', 'control', 'windows', 'activate')

        def configure(self, config):
            config = config.replace('[tools]', '''[tools]
window_inventory = { adapter = "native_x11" }
desktop_control = { adapter = "native_x11", fallback_to_xdotool = false }''')
            config = config.replace('rv283-operator', 'p238-operator').replace(
                f'127.0.0.1:{self.auth.server_port}/api/authz/forward-auth',
                '127.0.0.1:55446/api/authz/forward-auth')
            consumer = config[config.index('[consumers.fixture]'):]
            return config + '\n' + consumer.replace('[consumers.fixture]',
                '[consumers.agent-browser]\nselective_input = true').replace(
                '[consumers.fixture.pools.main]', '[consumers.agent-browser.pools.p238]')

        def gateway_environment(self):
            token = self.home / 'fixture-owner.token'
            with open(token, 'x', opener=lambda name, flags: os.open(name, flags, 0o600)) as stream:
                stream.write(secrets.token_hex(32))
            return {
                'REMOTE_VIEW_AGENT_BROWSER_HANDOFF_ENDPOINT': f'http://127.0.0.1:{args.owner_port}',
                'REMOTE_VIEW_AGENT_BROWSER_HANDOFF_TOKEN_FILE': str(token),
            }

        def control(self, request):
            if request['operation'] == 'acquire' and request['idempotency_key'] == 'native-2':
                # Leave one real desktop free for the browser's own acquisition.
                return {}
            return super().control(request)

        def run_consumer_workflow(self):
            run('openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
                '-keyout', args.results / 'tls.key', '-out', args.results / 'tls.crt',
                '-subj', '/CN=native.p238.test', '-addext',
                'subjectAltName=DNS:native.p238.test,DNS:browser.p238.test')
            (args.results / 'tls.key').chmod(0o600)
            env = {
                **os.environ,
                'AGENT_BROWSER_SMOKE_NATIVE_FIXTURE_HOME': str(args.results),
                'AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD': str(args.agent_browser.resolve()),
                'AGENT_BROWSER_SMOKE_BROWSER_EXECUTABLE': str(args.chrome.resolve()),
                'AGENT_BROWSER_SMOKE_BOUND_VIEWER_OUTAGE': '1',
                'AGENT_BROWSER_SMOKE_OWNER_PORT': str(args.owner_port),
                'AGENT_BROWSER_SMOKE_TIME_OBSERVER': str(tests / 'administrator_time_observation.py'),
            }
            if not (args.dashboard_selection or args.browser_picker):
                env['AGENT_BROWSER_SMOKE_OPERATOR_DISPLAY'] = '1'
            if args.matched_input:
                env['AGENT_BROWSER_SMOKE_MATCHED_INPUT'] = '1'
            if args.dashboard_selection:
                env['AGENT_BROWSER_SMOKE_DASHBOARD_SELECTION'] = '1'
            if args.browser_picker:
                env['AGENT_BROWSER_SMOKE_BROWSER_PICKER'] = '1'
            if args.handoff_admission:
                env['AGENT_BROWSER_SMOKE_HANDOFF_ADMISSION'] = '1'
            single_case = args.dashboard_selection or args.handoff_admission or args.browser_picker
            failed_paint = []
            modes = ('cdp_free',) if args.browser_picker else ('cdp',) if single_case else ('cdp', 'cdp_free')
            for mode in modes:
                for transport in (('websocket',) if single_case else ('websocket', 'http')):
                    label = f'{mode}-{transport}'
                    env['AGENT_BROWSER_SMOKE_CDP_FREE'] = '1' if mode == 'cdp_free' else '0'
                    env['AGENT_BROWSER_SMOKE_FORCE_HTTP'] = '1' if transport == 'http' else '0'
                    with (args.results / (label + '.log')).open('w') as output:
                        command = ['node', 'scripts/smoke-mcp-workflow-handoff.js']
                        if not (args.dashboard_selection or args.browser_picker):
                            # Give the operator browser its own authenticated X server so a
                            # second process can observe the actual composited viewer pixel.
                            command = ['--operator-display', *command]
                        supervisor = subprocess.Popen([
                            sys.executable, REPO / 'scripts/viewer-fixture-worker.py',
                            str(os.getpid()), '300', *command,
                        ], cwd=REPO, env=env, stdout=subprocess.PIPE, stderr=output, text=True)
                        try:
                            worker_pid, _ = supervisor.communicate()
                            status = supervisor.returncode
                        finally:
                            if supervisor.poll() is None:
                                supervisor.terminate()
                                supervisor.wait(timeout=15)
                            supervisor.stdout.close()
                    if status:
                        raise RuntimeError(f'{label} failed, see private log in {args.results}')
                    receipt = args.results / f'bound-outage-{mode}-{int(worker_pid)}.json'
                    observations = json.loads(receipt.read_text())
                    if args.browser_picker:
                        assert observations['browserPicker']['trustedNativeClick']
                    elif args.dashboard_selection:
                        assert observations['dashboardSelection']['status'] == 0
                    elif args.handoff_admission:
                        assert observations['handoffAdmission']['operatorSawOriginalPage']
                        assert observations['handoffAdmission']['peerPreserved']
                        assert observations['handoffAdmission']['originalEffectCount'] == 1
                    elif args.matched_input and not observations['matchedViewerInput']['accepted']:
                        failed_paint.append(label)
                        print(f'{label} exceeded one second; timing rows retained', flush=True)
                        continue
                    elif args.matched_input:
                        assert observations['matchedViewerInput']['rows']
                    else:
                        assert observations['boundViewerOutage']['rootViewer']
                    print(f'{label} passed', flush=True)
            if failed_paint:
                raise RuntimeError(f'Input-to-paint exceeded one second: {failed_paint}')

    args.adoption_roles = False
    fixture = PairedFixture(args)
    fixture.public = 'https://browser.p238.test:55440' if args.browser_picker else 'https://native.p238.test:55440'
    fixture.control_port = 55444
    fixture.gateway_port = 55441
    def interrupt(*_):
        raise KeyboardInterrupt

    previous = signal.signal(signal.SIGTERM, interrupt)
    try:
        fixture.setup()
    finally:
        try:
            fixture.cleanup()
        finally:
            signal.signal(signal.SIGTERM, previous)


if __name__ == '__main__':
    main()
