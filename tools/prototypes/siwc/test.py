"""Synthetic loopback tests for the sign-in companion. No QEMU or Internet."""
from http.client import HTTPConnection
from pathlib import Path
import secrets
import sys
import tempfile
import threading
import unittest
from urllib.parse import urlencode
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import companion as c


class Callback(unittest.TestCase):
    def setUp(self):
        self.params = dict(client_id='dynamic_agent_client', agent_name_hint=c.AGENT,
                           response_type='code', scope=c.SCOPE, resource='https://api.eve.test/v1',
                           ext_agent_host_id=uuid.uuid4().urn, code_challenge_method='S256',
                           nonce=secrets.token_urlsafe(), state=secrets.token_urlsafe(),
                           code_challenge=secrets.token_urlsafe(),
                           redirect_uri='http://127.0.0.1:1455/auth/callback')

    def test_late_failure_and_out_of_order_results(self):
        valid = ['start', 'issuer verified', 'key set received', 'ready', 'waiting', 'callback matched',
                 'identity verified', 'plan authorized', 'dispatch once', 'completed EVE_OK',
                 'local session cleared', 'revocation confirmed', 'finished']
        c.verify_success(valid, True)
        for bad in (valid + ['stopped'], valid[:-1], valid[:8] + valid[7:], valid[::-1], valid[:4] + valid[5:]):
            with self.assertRaises(SystemExit):
                c.verify_success(bad, True)

    def test_binding(self):
        def validate(params):
            return c.authorization(urlencode(params).encode(), self.params['redirect_uri'], False)
        params, url = validate(self.params)
        self.assertEqual(params, self.params)
        self.assertTrue(url.startswith('https://auth.eve.test/api/accounts/authorize?'))
        for key, value in [('resource', 'https://api.openai.com/v1'), ('redirect_uri', 'http://localhost:1455/auth/callback'),
                           ('client_id', 'unrelated'), ('code_verifier', 'never'), ('code_challenge_method', 'plain'),
                           ('scope', 'openid'), ('state', ''), ('client_secret', 'never')]:
            with self.assertRaises(ValueError):
                validate({**self.params, key:value})

    def test_strict_callback(self):
        valid = 'state=s&code=x&client_id=oaiapp_a'
        self.assertEqual(c.callback(valid, 's', True)['code'], 'x')
        for text in (valid + '&state=s', valid + '&code=x', valid + '&iss=other',
                     valid + '&client_id=oaiapp_b', 'state=no&error=access_denied',
                     'state=s&code=x', 'state=s&client_id=oaiapp_a'):
            with self.assertRaises(ValueError):
                c.callback(text,'s',True)
        self.assertNotIn('code', c.callback(valid + '&error=access_denied', 's', True))

    def test_local_origin_expiry_and_replay(self):
        with c.Loopback((c.LOOP,0),c.Browser) as server:
            server.authority=f'{c.LOOP}:{server.server_port}'
            server.live=False
            server.expired=lambda:False
            server.csrf='form'
            server.started=False
            server.result=None
            server.fields={'state':'s'}
            server.authorize='https://auth.eve.test/api/accounts/authorize'
            def browser(method, path, host=None, origin=None, csrf='form'):
                task=threading.Thread(target=server.handle_request,daemon=True)
                task.start()
                conn=HTTPConnection(c.LOOP, server.server_port, timeout=3)
                try:
                    conn.request(method,path,body=urlencode({'csrf':csrf}),headers={
                        'Host':host or server.authority, 'Origin':origin or 'http://'+server.authority})
                    reply=conn.getresponse()
                    reply.read()
                    self.assertEqual(reply.getheader('Referrer-Policy'),
                                     'same-origin' if path == '/' else 'no-referrer')
                    return reply.status
                finally:
                    conn.close()
                    task.join(3)
            self.assertEqual(browser('GET','/',host='bad.test'),403)
            self.assertEqual(browser('GET','/'),200)
            self.assertEqual(browser('POST','/continue',origin='null'),403)
            self.assertEqual(browser('POST','/continue',origin='https://other.test'),403)
            self.assertEqual(browser('POST','/continue',csrf='stale'),403)
            self.assertEqual(browser('POST','/continue'),303)
            self.assertEqual(browser('POST','/continue'),403)
            path='/auth/callback?state=s&code=x&client_id=client'
            self.assertEqual(browser('GET',path),303)
            self.assertEqual(browser('GET',path),404)
            self.assertEqual(browser('GET','/auth/complete'),200)
            server.expired=lambda:True
            self.assertEqual(browser('GET','/'),403)

    def test_wrong_vm_never_opens_browser(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            with c.serve('live', {'run':'.'}, root) as server:
                (root/'serial.log').write_text('proc 1: siwc fingerprint wrong\n',newline='\n')
                self.params['redirect_uri']=f'http://127.0.0.1:{server.redirect}/auth/callback'
                self.params['resource']='https://api.openai.com/v1'
                with self.assertRaises(ValueError):
                    server.approve(urlencode(self.params).encode())
                self.assertFalse(server.used)


if __name__=='__main__':
    unittest.main()
