"""Worker agents pull Monti's ready work with their own token; run after `cargo build`.

A fake Monti offers one ticket and records every call, so no Monti install is needed. The
controller has XENIA_MONTI_URL but no XENIA_MONTI_TOKEN: worker agents bring their own.
"""
import http.server, json, os, pathlib, socket, sqlite3, subprocess, tempfile, threading, time, urllib.error, urllib.request

TICKET = "0193a5e2-7c4b-7000-8000-000000000001"
calls = []

class FakeMonti(http.server.BaseHTTPRequestHandler):
    def handle_call(self):
        length = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(length) or b"{}")
        calls.append((self.command, self.path, body, self.headers.get("Authorization")))
        reply = {}
        if self.path == "/api/v1/ready-work":
            claimed = any(p.endswith("/claim") for _, p, _, _ in calls)
            reply = [] if claimed else [{"ticket": {"id": TICKET, "title": "Fix the thing", "spec": "## Plan\nDo it.", "plan_approved_by": "don"}, "project_name": "xenia", "groups": []}]
        if self.path == "/api/v1/actors":
            reply = [{"id": "don", "kind": "human", "display_name": "Don"}]
        data = json.dumps(reply).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    do_GET = do_POST = do_PUT = handle_call
    def log_message(self, *args):
        pass

def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]

monti = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeMonti)
threading.Thread(target=monti.serve_forever, daemon=True).start()
binary = str(pathlib.Path(os.environ.get("XENIA_TEST_BINARY", "target/debug/xenia.exe" if os.name == "nt" else "target/debug/xenia")).resolve())
with tempfile.TemporaryDirectory(prefix="xenia-worker-agents-") as tmp:
    root = pathlib.Path(tmp)
    port = free_port()
    admin = "synthetic-worker-agents-admin-token-1"
    url = f"http://127.0.0.1:{port}/api/"
    env = {k: v for k, v in os.environ.items() if k != "XENIA_MONTI_TOKEN"} | {
        "XENIA_TOKEN": admin, "XENIA_LISTEN": f"127.0.0.1:{port}", "XENIA_DB": str(root / "controller.db"),
        "XENIA_MONTI_URL": f"http://127.0.0.1:{monti.server_address[1]}"}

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

    def sql(statement, *args):
        # Why: closed explicitly, or Windows keeps the file locked and the temp directory cannot be removed.
        db = sqlite3.connect(root / "controller.db")
        with db:
            db.execute(statement, args)
        db.close()

    process = subprocess.Popen([binary, "controller"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            try:
                api("state"); break
            except OSError:
                time.sleep(0.05)
        project = api("projects", {"name": "xenia", "repository": "xenia"})["id"]
        manual = api("jobs", {"project_id": project, "runner": "claude", "prompt": "x", "monti_ticket_id": TICKET}, status=400)
        assert "XENIA_MONTI_TOKEN" in manual["error"], manual
        assert calls == [], calls

        sql("INSERT INTO nodes(id,name,capacity,last_seen,runners,eligible) VALUES('mini','Mac mini',1,?,'[\"claude\"]',?)", int(time.time()), json.dumps([project]))
        refused = api("worker-agents", {"name": "Mini", "node_id": "mini", "runner": "codex", "monti_token": "agent-token"}, status=400)
        assert "codex runner" in refused["error"], refused
        agent = api("worker-agents", {"name": "Mini", "node_id": "mini", "runner": "claude", "monti_token": "agent-token", "instructions": "Keep it small."})["id"]
        # Automatic pickup is opt-in per project: until it is on, the agent does not ask Monti.
        until(lambda: api("worker-agents", method="GET")["agents"][0]["last_note"] == "No project is turned on for automatic pickup")
        assert calls == [], calls
        api("worker-agents/projects", {"project_id": project, "auto_pull": True})
        assert api("worker-agents", method="GET")["projects"] == [{"id": project, "name": "xenia", "auto_pull": True}]

        claim = until(lambda: next((c for c in calls if c[1].endswith("/claim")), None))
        assert claim[1] == f"/api/v1/tickets/{TICKET}/claim" and claim[3] == "Bearer agent-token", claim
        assert all(c[3] == "Bearer agent-token" for c in calls), calls
        listed = until(lambda: next((a for a in api("worker-agents", method="GET")["agents"] if a["status"] == "working"), None))
        assert listed["id"] == agent and listed["token_hint"] == "oken" and "monti_token" not in listed, listed
        job = listed["live_jobs"][0]["job_id"]
        state = api("state", method="GET")
        prompt = next(j["prompt"] for j in state["jobs"] if j["id"] == job)
        assert prompt.startswith("Keep it small.\n\nMonti ticket ") and "## Plan\nDo it." in prompt, prompt
        assert api("monti-links", method="GET")["links"][0]["agent_id"] == agent

        until(lambda: any(p == "/api/v1/heartbeat" and a == "Bearer agent-token" for _, p, _, a in calls))
        held = api(f"worker-agents/{agent}/delete", {}, status=400)
        assert "still holds a Monti claim" in held["error"], held

        sql("UPDATE jobs SET state='succeeded', branch='xenia/fix', worktree='/w/fix' WHERE id=?", job)
        sql("INSERT INTO agent_prs(job_id,branch,state,updated) VALUES(?,'xenia/fix','not_pushed',0)", job)
        status = until(lambda: next((c for c in calls if c[1].endswith("/status")), None))
        assert status[3] == "Bearer agent-token" and status[2]["to"] == "in_review", status
        until(lambda: api("monti-links", method="GET")["links"][0]["state"] == "reported")
        api(f"worker-agents/{agent}/pause", {})
        assert api("worker-agents", method="GET")["agents"][0]["status"] == "paused"
        api(f"worker-agents/{agent}/delete", {})
        assert api("worker-agents", method="GET")["agents"] == []
    finally:
        process.terminate()
        process.wait(timeout=5)
        monti.shutdown()
print("Worker agents API ok")
