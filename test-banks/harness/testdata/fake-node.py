#!/usr/bin/env python3
"""A stand-in for the node, for the harness's own tests: answers /v1/health and /v1/do, writes made.jsonl and
activity.jsonl as the node does, and starts two processes shaped like a browser (one its child, one detached), each
naming the node's home in a --user-data-dir. `agent new bank` prints a key. control.json beside this file says which
value to stall on. It asks no site."""
import json, os, subprocess, sys, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HOME = os.environ['UNBROWSE_HOME']
CONTROL, _d = None, os.path.dirname(os.path.abspath(__file__))
while _d != '/' and CONTROL is None:  # the test's control.json, in a folder above wherever the binary was pinned
    CONTROL = os.path.join(_d, 'control.json') if os.path.exists(os.path.join(_d, 'control.json')) else None
    _d = os.path.dirname(_d)
if sys.argv[1:3] == ['agent', 'new']:
    print('made key unb_' + 'x' * 20)
    sys.exit(0)
os.makedirs(os.path.join(HOME, 'routes'), exist_ok=True)
port = json.load(open(os.path.join(HOME, 'settings.json')))['api_port']
chrome = [sys.executable, '-c', 'import time; time.sleep(900)', '--user-data-dir=%s/profiles/fake' % HOME]
subprocess.Popen(chrome)                                    # a child of the node
subprocess.Popen(chrome + ['--type=renderer'], start_new_session=True,  # one that is not
                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def line(name, row):
    with open(os.path.join(HOME, name), 'a') as f:
        f.write(json.dumps(row) + '\n')


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def reply(self, obj, code=200):
        b = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header('content-type', 'application/json')
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        self.reply({'ok': True})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get('content-length') or 0)) or b'{}')
        q = urllib.parse.urlsplit(body.get('url', '')).query
        value = (urllib.parse.parse_qsl(q) or [('', '')])[0][1]
        # A background try of the page, as the node starts one behind a learn: its own browser, its own profile under
        # the node's temp folder, in a session of its own (it outlives the node unless something stops it).
        tries = os.path.join(os.environ.get('TMPDIR', HOME), 'unbrowse-node-tries', 'try1', 'profile')
        subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(900)', '--user-data-dir=' + tries], start_new_session=True,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            ctl = json.load(open(CONTROL))
        except (OSError, ValueError, TypeError):
            ctl = {}
        if ctl.get('stall_on') == value:
            time.sleep(ctl.get('stall_s', 120))
        known = os.path.exists(os.path.join(HOME, 'fake-learned'))
        if not known:
            open(os.path.join(HOME, 'fake-learned'), 'w').close()
            line('activity.jsonl', {'kind': 'learn', 'what': 'Walked the page', 'result': 'done'})
        line('made.jsonl', {'route': 'r1', 'ok': True, 'rung': 0, 'steps': [0], 'browser': False, 'model_requests': 0})
        data = {'items': [] if value == 'zqxvkjwpf' else [value + ' one', value + ' two']}
        self.reply({'how': 'called' if known else 'learned', 'route': {'id': 'r1'}, 'result': {'ok': True, 'ms': 5, 'browser': False, 'data': data}})


ThreadingHTTPServer(('127.0.0.1', port), H).serve_forever()
