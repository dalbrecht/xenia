"""Cross-origin API access is limited to XENIA_ALLOWED_ORIGINS, and still needs a token."""
import os
import pathlib
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

ALLOWED = 'https://monti.example:5375'
with tempfile.TemporaryDirectory(prefix='xenia-cors-') as tmp:
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    root = 'synthetic-controller-cors-token'
    env = os.environ | {'XENIA_DB': str(pathlib.Path(tmp) / 'db'), 'XENIA_TOKEN': root,
                        'XENIA_LISTEN': f'127.0.0.1:{port}', 'XENIA_ALLOWED_ORIGINS': ALLOWED + ', *'}
    binary = os.environ.get('XENIA_TEST_BINARY', 'target/debug/xenia')

    def call(method, origin=None, token=root):
        headers = {} if origin is None else {'Origin': origin}
        if token:
            headers['Authorization'] = 'Bearer ' + token
        req = urllib.request.Request(f'http://127.0.0.1:{port}/api/state', method=method, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=3) as r:
                return r.status, r.headers
        except urllib.error.HTTPError as e:
            return e.code, e.headers

    proc = subprocess.Popen([binary, 'controller'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            try:
                call('GET')
                break
            except OSError:
                time.sleep(.05)
        status, headers = call('OPTIONS', ALLOWED, token=None)
        assert status == 204, status
        assert headers['Access-Control-Allow-Origin'] == ALLOWED
        assert 'authorization' in headers['Access-Control-Allow-Headers']
        status, headers = call('GET', ALLOWED)
        assert status == 200 and headers['Access-Control-Allow-Origin'] == ALLOWED
        status, headers = call('GET', ALLOWED, token='wrong-token')
        assert status == 401, 'an allowed origin still needs a valid token'
        status, headers = call('OPTIONS', 'https://evil.example', token=None)
        assert status == 403 and headers['Access-Control-Allow-Origin'] is None
        status, headers = call('GET', 'https://evil.example')
        assert headers['Access-Control-Allow-Origin'] is None, 'unlisted origins get no CORS grant'
        status, headers = call('GET')
        assert status == 200 and headers['Access-Control-Allow-Origin'] is None
    finally:
        proc.terminate()
        proc.wait(timeout=5)
print('cors api ok')
