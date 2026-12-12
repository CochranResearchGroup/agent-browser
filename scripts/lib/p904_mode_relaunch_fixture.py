"""Public mode owner and real human keyboard on the fixture's isolated shared X desktop."""
import json
import subprocess
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread


def qualify_mode_relaunch(env, artifacts, task, peer, daemon, arrow):
    class Page(BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header('Content-Type', 'text/html')
            self.end_headers()
            self.wfile.write(b"""<title>Loading</title><input autofocus onfocus="document.title='Mode input'" oninput="document.title=this.value">""")

        def log_message(self, *_):
            pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Page)
    Thread(target=server.serve_forever, daemon=True).start()
    url = 'http://127.0.0.1:'+str(server.server_address[1])+'/'
    def keyboard(*args):
        return subprocess.run(['xdotool',*args],env=env,check=True,capture_output=True,text=True).stdout.strip()
    def title_contains(expected):
        stop=time.monotonic()+12
        while time.monotonic()<stop:
            title=keyboard('getactivewindow','getwindowname')
            if expected in title:return
            time.sleep(.1)
        raise AssertionError('Expected foreground title '+expected+', got '+title)
    def type_as_human(marker):
        keyboard('key','ctrl+l')
        keyboard('type','--clearmodifiers',url)
        keyboard('key','Return')
        title_contains('Mode input')
        # Chromium may finish swapping the document after its first autofocus.
        # Wait for one independently delivered key before replacing the field.
        for _ in range(30):
            keyboard('key','x')
            if 'x' in keyboard('getactivewindow','getwindowname'):
                break
            time.sleep(.1)
        else:
            raise AssertionError('The page never received a physical keyboard event')
        keyboard('key','ctrl+a')
        keyboard('type','--delay','60','--clearmodifiers',marker)
        title_contains(marker)
    evidence=[]
    try:
        type_as_human('Human before relaunch')
        print('Verified physical keyboard with automation disabled before relaunch.',flush=True)
        for mode in ('cdp_free','cdp'):
            operation=str(uuid.uuid4())
            def cmd(choice,**params):
                print(f'Mode owner {choice} {mode}.',flush=True)
                reply=daemon('browser_session_mode_convert',choice=choice,mode=mode,operationId=operation,tabId=task['tabId'],**params)
                assert reply['success'],reply
                print(f"Owner returned {reply['data'].get('phase')}: {reply['data'].get('failure') or 'no failure'}.",flush=True)
                return reply['data']
            prepared=cmd('prepare')
            assert set(prepared['affectedTaskIds'])=={task['taskId'],peer['taskId']},prepared
            changed=cmd('relaunch',ownerConfirmed=True)
            assert changed['phase']=='completed' and changed['observedMode']==mode,changed
            assert len(prepared['affectedTabs'])==2 and prepared['selectedTabId']==task['tabId'],prepared
            assert changed['selectedTabId']==task['tabId']
            assert arrow('automation_status') is False
            type_as_human('Human input '+mode)
            blocked=(daemon('native_input',actions=[{'type':'key','key':'x'}]) if mode=='cdp_free'
                     else daemon('clipboard',operation='paste'))
            assert not blocked['success'] and 'automation_input_blocked' in json.dumps(blocked),blocked
            title_contains('Human input '+mode)
            status=daemon('browser_session_status')['data']
            assert task['tabId'] in status['tabs'] and peer['tabId'] in status['tabs']
            evidence.append({'observedMode':mode,'sameLogicalTab':True,'peerRetained':True,'automationInputEnabled':False,'humanKeyboardObserved':True,'agentInputBlocked':True})
        (artifacts/'mode-input-evidence.json').write_text(json.dumps(evidence,indent=2)+'\n')
    finally:
        server.shutdown()
        server.server_close()
