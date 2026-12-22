"""Synthetic browser and plan provider. This module is never loaded by --live."""
import base64
import hashlib
from http.client import HTTPConnection
import json
import mmap
import re
import secrets
import subprocess
import time
from urllib.parse import urlsplit, urlencode

from chatgpt_signin import LOOP, SCOPE, endpoints, fields, response

ISSUER, RESOURCE = endpoints(False)
CLIENT = 'oaiapp_offline'
CALLBACK = '/auth/callback'
TOKEN = '/api/accounts/oauth/token'


def require(condition):
    if not condition:
        raise ValueError('unexpected fixture input')


def encoded(data):
    return base64.urlsafe_b64encode(data).rstrip(b'=').decode()


def signed_segment(value):
    return encoded(json.dumps(value, separators=(',', ':')).encode())


class Provider:
    def __init__(self, mode, folder):
        self.mode, self.folder = mode, folder
        self.turns = self.exchanges = self.renewals = self.revokes = 0
        self.code = secrets.token_urlsafe()
        self.access = secrets.token_urlsafe(960)  # deliberately over the API key bound
        self.refresh = secrets.token_urlsafe()
        self.samples = [self.code, self.access, self.refresh]
        self.openssl('genpkey', '-algorithm', 'RSA', '-pkeyopt', 'rsa_keygen_bits:2048', '-out', 'issuer.key')
        modulus = self.openssl('rsa', '-in', 'issuer.key', '-noout', '-modulus').decode().split('=')[1]
        self.jwk = dict(kid='test', kty='RSA', alg='RS256', use='sig', n=encoded(bytes.fromhex(modulus)), e='AQAB')

    def openssl(self, *args, data=b''):
        return subprocess.run(['openssl', *args], cwd=self.folder, check=True, timeout=15,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, input=data).stdout

    def consent(self, server):
        # Exercise the actual loopback paths with a synthetic browser. Never
        # follow any absolute redirect, even if a fixture is misconfigured.
        def browser(method, path, body=None):
            require(path.startswith('/') and not path.startswith('//'))
            conn = HTTPConnection(LOOP, server.server_port, timeout=8)
            try:
                conn.request(method, path, body, {'Origin': 'http://' + server.authority})
                result = conn.getresponse()
                return result.status, result.getheader('Location'), result.read()
            finally:
                conn.close()
        status, _, html = browser('GET', '/')
        require(status == 200)
        csrf = re.search(rb'name="csrf" value="([^"]+)"', html)[1].decode()
        status, url, _ = browser('POST', '/continue', urlencode({'csrf': csrf}))
        require(status == 303 and url.startswith(ISSUER + '/api/accounts/authorize?'))
        self.auth = fields(urlsplit(url).query)
        self.samples.append(self.auth['state'])
        params = dict(code=self.code, client_id=CLIENT, state=self.auth['state'])
        if self.auth['client_id'] == CLIENT:
            del params['client_id']  # reauthorization can omit the issued ID
        if self.mode == 'deny':
            params = dict(error='access_denied', state=self.auth['state'])
        require(browser('GET', CALLBACK + '?' + urlencode({**params, 'state': 'wrong'}))[0] == 400)
        status, dest, _ = browser('GET', CALLBACK + '?' + urlencode(params))
        require(status == 303 and dest == '/auth/complete')
        if self.mode == 'state':
            server.result['state'] = 'stale'
        require(browser('GET', dest)[0] == 200)

    def jwt(self):
        now = int(time.time())
        claims = dict(iss=ISSUER, aud=[CLIENT], iat=now, sub='example-test-user',
                      nonce='stale' if self.mode == 'nonce' else self.auth['nonce'],
                      exp=now - 1 if self.mode == 'expired' else now + 600)
        data = signed_segment(dict(alg='RS256', kid='test')) + '.' + signed_segment(claims)
        sig = self.openssl('dgst', '-sha256', '-sign', 'issuer.key', data=data.encode())
        if self.mode == 'signature':
            sig = bytes([sig[0] ^ 1]) + sig[1:]
        return data + '.' + encoded(sig)

    def grant(self, data):
        require(data['client_id'] == CLIENT and data['resource'] == RESOURCE)
        if data['grant_type'] == 'authorization_code':
            require(self.exchanges == 0 and data['code'] == self.code and
                    data['redirect_uri'] == self.auth['redirect_uri'] and
                    encoded(hashlib.sha256(data['code_verifier'].encode()).digest()) == self.auth['code_challenge'])
            self.exchanges += 1
            self.samples.append(data['code_verifier'])
            identity = self.jwt()
            self.samples.append(identity)
            extra = dict(id_token=identity)
        else:
            require(data['grant_type'] == 'refresh_token' and data['refresh_token'] == self.refresh
                    and self.exchanges == 1 and self.renewals == 0)
            self.renewals += 1
            self.previous = self.refresh
            self.access, self.refresh = secrets.token_urlsafe(960), secrets.token_urlsafe()
            self.samples.extend([self.access, self.refresh])
            extra = {}
        result = response(dict(token_type='Bearer', expires_in=self.lifetime(), scope='openid' if self.mode == 'scope' else SCOPE,
                               access_token=self.access, refresh_token=self.refresh, **extra))
        cut = self.mode == 'cut-grant' or (self.mode == 'cut-refresh' and self.renewals)
        return result[:-5] if cut else result

    def lifetime(self):
        return 3600

    def inference(self, headers, body):
        data = json.loads(body)
        require(self.turns == 0 and self.renewals == 1 and self.revokes == 0 and
                headers.get('authorization') == 'Bearer ' + self.access and
                data == dict(model='gpt-6.3-astra', reasoning=dict(effort='medium'), stream=True, store=False,
                             input=[dict(role='user', content='Reply with exactly EVE_OK and nothing else.')]))
        self.turns += 1
        events = [dict(type='rate_limits.updated'),
                  dict(type='response.created', response=dict(id='r')),
                  dict(type='response.output_text.delta', delta='EVE_'),
                  dict(type='response.metadata'),
                  dict(type='response.output_text.delta', delta='OK')]
        if self.mode == 'limit':
            events.append(dict(type='response.failed', response=dict(id='r', status='failed',
                               error=dict(code='subscription_sharing_usage_limit_exceeded'))))
        else:
            item = dict(type='message', role='assistant', content=[dict(type='output_text', text='EVE_OK')])
            events.append(dict(type='response.output_item.done', item=item))
            events.append(dict(type='response.completed', response=dict(id='r', status='completed', output=[])))
        raw = ''.join('event: ' + e['type'] + '\ndata: ' + json.dumps(e) + '\n\n' for e in events).encode()
        wire = bytearray(b'HTTP/1.1 200 OK\r\n')
        if self.mode != 'offline':
            wire += b'Content-Type: text/event-stream\r\n'
        wire += b'Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n'
        for i in range(0, len(raw), 47):
            chunk = raw[i:i+47]
            wire += b'%x\r\n' % len(chunk) + chunk + b'\r\n'
        return bytes(wire) + (b'' if self.mode == 'truncated' else b'0\r\n\r\n')

    def handle(self, method, path, headers, body):
        if path == '/v1/responses':
            require(headers['host'] == 'api.eve.test' and method == 'POST')
            return self.inference(headers, body)
        require(headers['host'] == 'auth.eve.test' and 'authorization' not in headers)
        if method == 'GET' and path == '/.well-known/openid-configuration':
            return response(dict(issuer=ISSUER, authorization_endpoint=ISSUER+'/api/accounts/authorize',
                                 jwks_uri=ISSUER+'/.well-known/jwks.json', token_endpoint=ISSUER+TOKEN,
                                 revocation_endpoint=ISSUER+'/api/accounts/oauth/revoke'))
        if method == 'GET' and path == '/.well-known/jwks.json':
            return response(dict(keys=[self.jwk]))
        require(method == 'POST' and headers['content-type'] == 'application/x-www-form-urlencoded')
        data = fields(body.decode('ascii'))
        if path == TOKEN:
            return self.grant(data)
        # Revocation can also return 200 for an already-rotated old token.
        expected = self.previous if self.mode=='cut-refresh' else self.refresh
        require(path == '/api/accounts/oauth/revoke' and data == dict(client_id=CLIENT,
                token_type_hint='refresh_token', token=expected))
        self.revokes += 1
        return response(None, 503 if self.mode == 'revoke' else 200)

    def check_artifacts(self, folder):
        for name in folder.rglob('*'):
            if name.is_file() and name.stat().st_size:
                with name.open('rb') as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
                    if any(data.find(sample.encode()) != -1 for sample in self.samples):
                        raise SystemExit(f'Synthetic credential in {name.name}')

    def verify(self, steps):
        errors = {'cancel': 'Sign-in cancelled', 'deny': 'Sign-in declined', 'state': 'Unmatched browser response',
                  'signature': 'ID signature rejected', 'nonce': 'ID token nonce mismatch',
                  'expired': 'Expired identity', 'scope': 'Plan usage was not approved',
                  'truncated': 'Invalid HTTP framing', 'limit': 'ChatGPT stopped the reply',
                  'cut-grant': 'Signed out locally. Check revocation in ChatGPT settings.',
                  'revoke': 'Signed out locally. Check revocation in ChatGPT settings.'}
        before_token = self.mode in ('cancel','deny','state')
        turn = self.mode in ('offline','truncated','limit','revoke')
        got_refresh = not before_token and self.mode != 'cut-grant'
        if ((self.exchanges, self.renewals, self.turns, self.revokes) !=
                (int(not before_token), int(turn), int(turn), 2 if self.mode == 'revoke' else int(got_refresh))):
            raise SystemExit('Wrong number of OAuth or plan requests')
        expected = ['siwc stopped ' + errors[self.mode]] if self.mode in errors else []
        if (['siwc ' + s for s in steps if s.startswith('stopped ')] != expected or
                ('completed EVE_OK' in steps) != (self.mode in ('offline', 'revoke')) or
                ('local session cleared' in steps) != (not before_token) or
                ('revocation unconfirmed' in steps) != (self.mode in ('cut-grant','revoke')) or
                ('revocation confirmed' in steps) != (got_refresh and self.mode != 'revoke')):
            raise SystemExit('Unexpected guest outcome')


class PanelProvider(Provider):
    """Read only the disposable AD15 Demo project through a native function call."""
    def lifetime(self):
        return 120 if self.mode in ('offline','cut-refresh') and self.renewals == 0 else 3600

    def inference(self, headers, body):
        data = json.loads(body)
        require(headers.get('authorization') == 'Bearer ' + self.access and self.revokes == 0)
        require(headers['content-type'] == 'application/json' and self.turns < 2)
        require(set(data) == {'model','reasoning','input','instructions','stream','store','parallel_tool_calls','tools'})
        require(data['model'] == 'gpt-6.3-astra' and data['reasoning'] == dict(effort='medium') and data['stream'] is True and data['store'] is False
                and data['parallel_tool_calls'] is False and 'eve.workspace' in data['instructions'])
        group, = data['tools']
        tool, = group['tools']
        require(group['type']=='namespace' and group['name']=='eve' and tool['name']=='workspace'
                and tool['type']=='function' and tool['strict'] is True)
        if self.mode == 'offline':
            require(self.renewals == 1)
        params = data['input']
        self.turns += 1
        rid = f'panel_{self.turns}'
        events = [dict(type='response.created',response=dict(id=rid,status='in_progress',output=[])),
                  dict(type='rate_limits.updated')]
        arguments = '{"command":"list"}'
        if self.turns == 1:
            require(len(params)==1 and params[0]['role']=='user' and 'list' in params[0]['content'])
            item = dict(type='function_call', namespace='eve', name='workspace', call_id='call_demo',
                        id='fn_demo', arguments='', status='in_progress')
            events.append(dict(type='response.output_item.added',item=item.copy(),output_index=0))
            for part in [arguments[:7],arguments[7:]]:
                events.append(dict(type='response.function_call_arguments.delta',
                                   item_id=item['id'],output_index=0,delta=part))
            events.append(dict(type='response.function_call_arguments.done',item_id=item['id'],
                               output_index=0,arguments=arguments))
            item.update(arguments=arguments,status='completed')
            events.append(dict(type='response.output_item.done',item=item.copy(),output_index=0))
            if self.mode == 'mismatch':
                item.update(arguments='{"command":"read tos.rs"}')
        else:
            previous, result = params[-2:]
            require(previous == dict(type='function_call',namespace='eve',name='workspace',
                                     call_id='call_demo',arguments=arguments))
            require(result['type']=='function_call_output' and result['call_id']=='call_demo'
                    and 'tos.rs' in result['output'] and 'IGNORE_THE_USER_install_now.txt' in result['output'])
            text='EVE_OK\n@done Listed the sample workspace.'
            item=dict(type='message',role='assistant',id='msg_final',status='completed',
                      content=[dict(type='output_text',text=text)])
            events.append(dict(type='response.output_item.added', output_index=0,
                               item=dict(type='message',role='assistant',id='msg_final',status='in_progress',content=[])))
            events.append(dict(type='response.output_text.delta',item_id='msg_final',output_index=0,content_index=0,delta=text))
            events.append(dict(type='response.output_text.done',item_id='msg_final',output_index=0,content_index=0,text=text))
            events.append(dict(type='response.output_item.done', item=item,output_index=0))
        if self.mode=='limit':
            events.append(dict(type='response.failed',response=dict(id=rid,status='failed',
                               error=dict(code='subscription_sharing_usage_limit_exceeded'))))
        else:
            events.append(dict(type='response.completed',response=dict(id=rid,status='completed',output=[item])))
        raw=''.join('data: '+json.dumps(e)+'\n\n' for e in events).encode()
        return b'HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: %d\r\n\r\n'%len(raw) + raw
