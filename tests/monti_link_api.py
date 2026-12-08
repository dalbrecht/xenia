"""Jobs for Monti tickets claim, heartbeat and report back; run after `cargo build`.

A fake Monti records every call, so no Monti install is needed.
"""
import http.server, json, os, pathlib, socket, sqlite3, subprocess, tempfile, threading, time, urllib.error, urllib.request

TICKET = "0193a5e2-7c4b-7000-8000-000000000001"
REFUSED = "0193a5e2-7c4b-7000-8000-000000000002"
calls = []

class FakeMonti(http.server.BaseHTTPRequestHandler):
    def handle_call(self):
        length = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(length) or b"{}")
        calls.append((self.command, self.path, body, self.headers.get("Authorization")))
        status, reply = 200, {}
        if REFUSED in self.path:
            status, reply = 409, {"code": "conflict", "message": "ticket is already claimed"}
        data = json.dumps(reply).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    do_POST = do_PUT = handle_call
    def log_message(self, *args):
        pass

def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]

monti = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeMonti)
threading.Thread(target=monti.serve_forever, daemon=True).start()
binary = str(pathlib.Path(os.environ.get("XENIA_TEST_BINARY", "target/debug/xenia.exe" if os.name == "nt" else "target/debug/xenia")).resolve())
with tempfile.TemporaryDirectory(prefix="xenia-monti-link-") as tmp:
    root = pathlib.Path(tmp)
    port = free_port()
    admin = "synthetic-monti-link-admin-token-1"
    url = f"http://127.0.0.1:{port}/api/"
    env = os.environ | {"XENIA_TOKEN": admin, "XENIA_LISTEN": f"127.0.0.1:{port}", "XENIA_DB": str(root / "controller.db"),
                        "XENIA_MONTI_URL": f"http://127.0.0.1:{monti.server_address[1]}", "XENIA_MONTI_TOKEN": "monti-worker-token"}

    def api(path, body=None, status=200, method=None):
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(url + path, data, {"Authorization": "Bearer " + admin, "Content-Type": "application/json"}, method=method)
        try:
            with urllib.request.urlopen(req, timeout=15) as reply:
                assert reply.status == status, (path, reply.status)
                return json.load(reply)
        except urllib.error.HTTPError as error:
            text = error.read().decode()
            assert error.code == status, (path, error.code, text)
            return {"error": text}

    def until(check, seconds=40):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            value = check()
            if value:
                return value
            time.sleep(0.2)
        raise AssertionError("Timed out; Monti saw: %r" % calls)

    process = subprocess.Popen([binary, "controller"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            try:
                api("state"); break
            except OSError:
                time.sleep(0.05)
        project = api("projects", {"name": "monti", "repository": "monti"})["id"]
        refused = api("jobs", {"project_id": project, "runner": "codex", "prompt": "x", "monti_ticket_id": REFUSED}, status=400)
        assert "ticket is already claimed" in refused["error"], refused
        api("jobs", {"project_id": project, "runner": "codex", "prompt": "x", "monti_ticket_id": "not a ticket"}, status=400)
        missing = api("jobs", {"project_id": "nope", "runner": "codex", "prompt": "x", "monti_ticket_id": TICKET}, status=400)
        assert "Project not found" in missing["error"], missing
        assert calls[-1][:2] == ("POST", f"/api/v1/tickets/{TICKET}/release"), calls[-1]
        calls.clear()

        job = api("jobs", {"project_id": project, "runner": "codex", "prompt": "do it", "monti_ticket_id": TICKET, "_job_id": "forged"})["id"]
        assert job != "forged"
        assert [(m, p) for m, p, _, _ in calls] == [("POST", f"/api/v1/tickets/{TICKET}/claim"), ("PUT", f"/api/v1/tickets/{TICKET}/run")], calls
        assert calls[1][2] == {"system": "xenia", "run_id": job} and calls[0][3] == "Bearer monti-worker-token"
        until(lambda: any(p == "/api/v1/heartbeat" for _, p, _, _ in calls))
        assert api("monti-links", method="GET")["links"][0] == {**api("monti-links", method="GET")["links"][0], "job_id": job, "ticket_id": TICKET, "state": "claimed"}

        # Why: closed explicitly, or Windows keeps the file locked and the temp directory cannot be removed.
        db = sqlite3.connect(root / "controller.db")
        with db:
            db.execute("UPDATE jobs SET state='succeeded', node_id='mini', branch='xenia/fix', worktree='/w/fix' WHERE id=?", (job,))
            # The worker's push report: its pull request is open, so the review links it at once.
            db.execute("INSERT INTO agent_prs(job_id,repo,branch,state,url,updated) VALUES(?,'dalbrecht/monti','xenia/fix','open','https://github.com/dalbrecht/monti/pull/7',0)", (job,))
        db.close()
        status = until(lambda: next((c for c in calls if c[1].endswith("/status")), None))
        assert status[2] == {"to": "in_review", "note": f"Xenia job {job} finished on mini. Branch: xenia/fix. Worktree: /w/fix."}, status
        assert any(c[1].endswith("/run") and c[2].get("branch") == "xenia/fix" and c[2].get("url") == "https://github.com/dalbrecht/monti/pull/7" for c in calls), calls
        until(lambda: api("monti-links", method="GET")["links"][0]["state"] == "reported")
    finally:
        process.terminate()
        process.wait(timeout=5)
        monti.shutdown()
print("Monti link API ok")
