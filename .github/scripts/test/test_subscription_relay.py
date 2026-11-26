"""Guarantee the relay exposes model inference and keeps the ChatGPT credential private."""
from contextlib import closing, contextmanager
import http.client
from importlib.util import module_from_spec, spec_from_file_location
import io
import json
from pathlib import Path
import threading
import time
import unittest
from unittest.mock import Mock, patch

SOURCE = Path(__file__).resolve().parents[1] / 'subscription_relay.py'
SPEC = spec_from_file_location('subscription_relay', SOURCE)
assert SPEC and SPEC.loader
relay = module_from_spec(SPEC)
SPEC.loader.exec_module(relay)


class SubscriptionRelayTest(unittest.TestCase):
    def test_only_authorized_high_ultrafast_inference_reaches_openai(self):
        calls = []
        login = Mock()
        login.bearer.return_value = 'fixture-provider-access'

        @contextmanager
        def respond(grant, body):
            calls.append((grant, json.loads(body)))
            response = io.BytesIO(b'data: {"type":"response.completed"}\n\n')
            response.status = 200
            yield response

        key = 'fixture-key'
        with patch.object(relay, 'responses', respond), relay.create_server(('127.0.0.1', 0), key, login, 1) as server:
            thread = threading.Thread(target=server.serve_forever)
            thread.start()
            try:
                def request(path, body, token=key):
                    connection = http.client.HTTPConnection('127.0.0.1', server.server_port, timeout=5)
                    with closing(connection):
                        connection.request('POST', path, json.dumps(body), {'Authorization': 'Bearer ' + token})
                        response = connection.getresponse()
                        return response.status, response.read()

                body = {'model': 'gpt-6.2-sol', 'reasoning': {'effort': 'high'},
                        'service_tier': 'ultrafast', 'stream': True, 'store': True}
                self.assertEqual(request('/v1/responses', body, 'wrong')[0], 401)
                self.assertEqual(request('/v1/responses', dict(body, service_tier='default'))[0], 400)
                self.assertEqual(request('/v1/responses', dict(body, model='gpt-6.2-astra'))[0], 400)
                self.assertEqual(request('/v1/responses', dict(body, conversation='foreign'))[0], 400)
                self.assertEqual(request('/v1/responses', dict(body, tools=[{'type': 'file_search'}]))[0], 400)
                self.assertEqual(request('/v1/files', body)[0], 404)
                self.assertEqual(calls, [])
                status, result = request('/v1/responses', body)
                self.assertEqual(status, 200)
                self.assertEqual(result, b'data: {"type":"response.completed"}\n\n')
                self.assertEqual(calls, [('fixture-provider-access', dict(body, store=False))])
            finally:
                server.shutdown()
                thread.join()

    def test_expired_grant_is_refreshed_and_stays_in_the_relay(self):
        login = relay.OpenCodeLogin('opencode', Path('/fixture'))
        expiry = 0
        calls = []

        def command(*args):
            nonlocal expiry
            calls.append(args[0])
            if args[0] == 'run':
                expiry = int(time.time() * 1000) + 60000
                return b'OK'
            return json.dumps([{'active': True, 'integrationID': 'openai', 'value': {
                'type': 'oauth', 'methodID': 'chatgpt-token-sharing', 'access': 'fixture-access',
                'refresh': 'fixture-refresh', 'expires': expiry,
            }}]).encode()

        with patch.object(login, 'command', command):
            login.check()
            self.assertEqual(calls, ['auth'])
            calls.clear()
            self.assertEqual(login.bearer(), 'fixture-access')
            self.assertEqual(login.bearer(), 'fixture-access')
        self.assertEqual(calls, ['auth', 'run', 'auth'])


if __name__ == '__main__':
    unittest.main()
