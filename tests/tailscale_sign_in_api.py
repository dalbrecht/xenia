"""Tailscale sign-in: allowlisted login from loopback gets a device credential, nothing else does."""
import json
import os
import pathlib
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

with tempfile.TemporaryDirectory(prefix='xenia-tailscale-') as tmp:
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    root = 'synthetic-controller-tailscale-token'
    binary = os.environ.get('XENIA_TEST_BINARY', 'target/debug/xenia')

    def call(route, headers=None, body=b'{}', token=''):
        all_headers = {'Content-Type': 'application/json', **(headers or {})}
        if token:
            all_headers['Authorization'] = 'Bearer ' + token
        req = urllib.request.Request(f'http://127.0.0.1:{port}/api/' + route, body, all_headers)
        try:
            with urllib.request.urlopen(req, timeout=3) as r:
                return r.status, json.load(r), r.headers
        except urllib.error.HTTPError as e:
            text = e.read()
            return e.code, (json.loads(text) if text.startswith(b'{') else text.decode()), e.headers

    def start(logins):
        env = os.environ | {'XENIA_DB': str(pathlib.Path(tmp) / 'db'), 'XENIA_TOKEN': root,
                            'XENIA_LISTEN': f'127.0.0.1:{port}', 'XENIA_TAILSCALE_LOGINS': logins}
        proc = subprocess.Popen([binary, 'controller'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for _ in range(100):
            try:
                if call('state', token=root, body=None)[0] == 200:
                    return proc
            except OSError:
                pass
            time.sleep(.05)
        proc.terminate(); proc.wait(timeout=5)
        raise AssertionError('controller startup failed')

    don = {'Tailscale-User-Login': 'Don@Example.com'}
    p = start('don@example.com, other@example.com')
    try:
        status, body, headers = call('pairing/tailscale', don)
        assert status == 200, (status, body)
        assert headers['Cache-Control'] == 'no-store'
        credential = body['token']
        assert credential != root and body['expires'] > time.time()
        assert call('state', token=credential, body=None)[0] == 200
        assert call('heartbeat', token=credential, body=b'{"id":"w"}')[0] == 401

        status, body, _ = call('pairing/tailscale', {'Tailscale-User-Login': 'mallory@example.com'})
        assert (status, body['reason']) == (403, 'tailscale_login_not_allowed'), body
        status, body, _ = call('pairing/tailscale')
        assert (status, body['reason']) == (403, 'tailscale_sign_in_needs_tailscale_serve'), body
        status, _, _ = call('pairing/tailscale', {**don, 'Content-Type': 'text/plain'})
        assert status == 415
        status, body, _ = call('pairing/tailscale', don, body=None)
        assert (status, body['available'], body['reason']) == (200, True, None), body
        status, body, _ = call('pairing/tailscale', body=None)
        assert (status, body['available'], body['reason']) == (200, False, 'tailscale_sign_in_needs_tailscale_serve'), body
        req = urllib.request.Request(f'http://127.0.0.1:{port}/api/pairing/tailscale', method='DELETE')
        try:
            urllib.request.urlopen(req, timeout=3); raise AssertionError('DELETE accepted')
        except urllib.error.HTTPError as e:
            assert e.code == 405
        assert len(call('pairing/devices', token=root)[1]) == 1
        devices = call('pairing/devices', token=root)[1]
        assert len(devices) == 1, devices
    finally:
        p.terminate(); p.wait(timeout=5)

    p = start('')
    try:
        status, body, _ = call('pairing/tailscale', don)
        assert (status, body['reason']) == (403, 'tailscale_sign_in_off'), body
        assert 'XENIA_TAILSCALE_LOGINS' in body['error']
    finally:
        p.terminate(); p.wait(timeout=5)
print('tailscale sign-in api ok')
