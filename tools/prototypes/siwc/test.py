"""Synthetic loopback tests for the sign-in companion. No QEMU or Internet."""
from http.client import HTTPConnection
from pathlib import Path
import secrets
import socket
import ssl
import struct
import time
from unittest.mock import patch
import sys
import tempfile
import threading
import unittest
from urllib.parse import urlencode
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts'))
import chatgpt_signin as c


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

    def test_no_registration_switch_on_reauthorization(self):
        saved = {**self.params, 'client_id': 'oaiapp_saved'}
        del saved['agent_name_hint']
        data, url = c.authorization(urlencode(saved).encode(), saved['redirect_uri'], False, returning=True)
        self.assertNotIn('agent_name_hint', url)
        result = c.callback('state=s&code=x', 's', False, data['client_id'])
        self.assertEqual(result['client_id'], 'oaiapp_saved')
        for change in ('&client_id=other','&client_id=', '&client_id=dynamic_agent_client'):
            with self.assertRaises(ValueError):
                c.callback('state=s&code=x' + change, 's', False, data['client_id'])
        with self.assertRaises(ValueError):
            c.authorization(urlencode({**saved,'agent_name_hint':'other'}).encode(),
                            saved['redirect_uri'],False,returning=True)

    def test_host_identity_is_reused_without_reading_account_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            c.certificate(folder, True, persistent=True)
            old = (folder/'local.der').read_bytes()
            c.certificate(folder, True, persistent=True)
            self.assertEqual(old, (folder/'local.der').read_bytes())
            (folder/'local.pem').unlink()
            with self.assertRaises(SystemExit):
                c.certificate(folder, True, persistent=True)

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

    def test_live_helper_releases_ports_when_guest_leaves(self):
        # Only the local browser and certificate paths. No real provider
        # resolution or redirect. Exercise two successive, separate listeners.
        def local(*args):
            return [(socket.AF_INET, socket.SOCK_STREAM,0,'',('127.0.0.1',443))]
        saved = socket.getaddrinfo
        def resolver(name,*args):
            return local() if name in ('auth.openai.com','api.openai.com') else saved(name,*args)
        with patch.object(socket,'getaddrinfo',resolver):
            # Do not conflict with another developer's active panel sign-in.
            with socket.socket() as a,socket.socket() as b:
                a.bind((c.LOOP,0))
                b.bind((c.LOOP,0))
                port, browser = a.getsockname()[1], b.getsockname()[1]
            redirect=f'http://{c.LOOP}:{browser}/auth/callback'
            body=urlencode({**self.params,'resource':'https://api.openai.com/v1',
                            'redirect_uri':redirect}).encode()
            with patch.object(c,'PANEL_PORT',port),patch.object(c,'BROWSER_PORT',browser):
                for _ in range(2):
                    with c.serve('live',None,None,panel=True) as server:
                        with socket.create_connection((c.LOOP,port),timeout=5) as conn:
                            conn.sendall(b'Eve/1\n')
                            with conn.makefile('rb',buffering=0) as stream:
                                size=struct.unpack('!H',stream.read(2))[0]
                                cert=stream.read(size)
                            self.assertEqual(cert,server.ca.read_bytes())
                            ctx=ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
                            ctx.load_verify_locations(cadata=cert)
                            with ctx.wrap_socket(conn,server_hostname='callback.eve.test') as tls:
                                tls.sendall(b'POST /start HTTP/1.1\r\nHost: callback.eve.test\r\nContent-Length: %d\r\n\r\n'%len(body)+body)
                                end=time.monotonic()+5
                                while not server.used and time.monotonic()<end:time.sleep(.02)
                                self.assertTrue(server.used)
                        end=time.monotonic()+5
                        while server.listener.fileno()>=0 and time.monotonic()<end:time.sleep(.02)
                        self.assertLess(server.listener.fileno(),0)
                        self.assertIsNone(server.browser.result)
                        self.assertTrue(server.failed)


if __name__=='__main__':
    unittest.main()
