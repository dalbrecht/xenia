"""Remote terminal end to end: a real controller relays a real shell on a real worker; run after `cargo build`.

Covers the machine's switch, Tailscale-only access (a QR-paired device or another login's
credential is refused), the sign-in limit and who changed it, sessions bound to their browser, two sessions per node,
ending from the browser and from the machine, that the shell never sees the worker's credential,
and the metadata-only audit log."""
import json, os, pathlib, socket, sqlite3, subprocess, tempfile, time, urllib.error, urllib.request

windows = os.name == "nt"
# Why: on Windows the controller's database can stay locked for a moment after it exits.
with tempfile.TemporaryDirectory(prefix="xrt-", ignore_cleanup_errors=True) as tmp:
    root = pathlib.Path(tmp)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = "synthetic-remote-terminal-token-123456"
    url = f"http://127.0.0.1:{port}"
    binary = os.environ.get("XENIA_TEST_BINARY", "target/debug/xenia")
    clean = {k: v for k, v in os.environ.items() if not k.startswith("XENIA_")}
    db_path = root / "controller.db"
    env = clean | {"XENIA_TOKEN": token, "XENIA_LISTEN": f"127.0.0.1:{port}", "XENIA_DB": str(db_path), "XENIA_TAILSCALE_LOGINS": "tester@example.com,second@example.com"}
    home = root / "w"
    tailnet = {"tailscale-user-login": "tester@example.com"}

    def call(path, body=None, credential=token, headers=None, timeout=30):
        req = urllib.request.Request(f"{url}/api/{path}", None if body is None else json.dumps(body).encode(), {"Authorization": "Bearer " + credential, "Content-Type": "application/json"} | (headers or {}))
        try:
            with urllib.request.urlopen(req, timeout=timeout) as response:
                return response.status, json.load(response)
        except urllib.error.HTTPError as error:
            text = error.read()
            try:
                return error.code, json.loads(text)
            except ValueError:
                return error.code, {"text": text.decode(errors="replace")}

    def until(check, seconds=40, what="condition"):
        deadline = time.time() + seconds
        while time.time() < deadline:
            try:
                value = check()
                if value:
                    return value
            except OSError:
                pass
            time.sleep(0.2)
        raise AssertionError(f"timed out waiting for {what}")

    def cli(*args):
        return subprocess.run([binary, "worker", *args], env=worker_env, capture_output=True, text=True, timeout=30)

    def status(credential=token, headers=None):
        return call("terminal/status", {"node_id": "term"}, credential, headers)[1]

    procs = [subprocess.Popen([binary, "controller"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)]
    try:
        until(lambda: call("state")[0] == 200, what="the controller")
        worker_token = call("workers/enroll", {"id": "term"})[1]["token"]
        (root / "projects").mkdir()
        worker_env = clean | {"XENIA_WORKER_HOME": str(home), "XENIA_WORKER_TOKEN": worker_token, "XENIA_WORKER_DB": str(root / "worker.db"), "XENIA_STOP_FILE": str(root / "stop"), "XENIA_CONTROLLER": url, "XENIA_NODE_ID": "term", "XENIA_PROJECTS_ROOT": str(root / "projects")}
        procs.append(subprocess.Popen([binary, "worker"], env=worker_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        until(lambda: cli("status").returncode == 0, what="the worker")
        # A browser signed in with Tailscale holds a device credential with a sign-in time.
        code, device = call("pairing/tailscale", {}, "", tailnet)
        assert code == 200, device
        browser = device["token"]

        # Off on the machine by default: the page says why and how to turn it on.
        s = status(browser, tailnet)
        assert s["allowed_on_machine"] is False and s["access"]["ok"] is True and s["sign_in_limit"] == 30 * 86400, s
        code, refused = call("terminal/open", {"node_id": "term"}, browser, tailnet)
        assert code == 403 and refused["reason"] == "terminal_not_allowed_on_machine", refused
        assert "Terminal:    off" in cli("status").stdout

        assert cli("terminal", "on").returncode == 0
        until(lambda: (s := status(browser, tailnet))["allowed_on_machine"] and s["worker_connected"], what="the machine to allow terminals")

        # Tailscale only, and only with a Tailscale sign-in, never the controller token.
        assert status()["access"]["reason"] == "terminal_needs_tailscale"
        assert call("terminal/open", {"node_id": "term"}, browser)[1]["reason"] == "terminal_needs_tailscale"
        assert call("terminal/open", {"node_id": "term"}, token, tailnet)[1]["reason"] == "terminal_needs_tailscale_sign_in"
        assert call("terminal/open", {"node_id": "term"}, "not-a-credential", tailnet)[0] == 401
        # A device paired by QR code (which the controller token can mint) is no Tailscale sign-in.
        pair = call("pairing/create", {"origin": "https://controller.example"})[1]
        qr_device = call("pairing/redeem", {"code": pair["url"].split("#pair=")[1]}, "")[1]["token"]
        assert call("terminal/open", {"node_id": "term"}, qr_device, tailnet)[1]["reason"] == "terminal_needs_tailscale_sign_in"
        # A credential holds to the login it signed in as.
        assert call("terminal/open", {"node_id": "term"}, browser, {"tailscale-user-login": "second@example.com"})[1]["reason"] == "terminal_needs_tailscale_sign_in"

        def open_session():
            code, opened = call("terminal/open", {"node_id": "term", "cols": 100, "rows": 30}, browser, tailnet)
            assert code == 200, opened
            return opened["id"]

        def write(session, data):
            code, out = call("terminal/write", {"id": session, "data": data}, browser, tailnet)
            assert code == 200, out

        def read_until(session, *texts, after=0):
            seen = ""
            deadline = time.time() + 40
            while time.time() < deadline:
                code, out = call("terminal/read", {"id": session, "after": after}, browser, tailnet)
                assert code == 200, out
                seen += out["data"]
                after = out["next"]
                # Windows' ConPTY asks where the cursor is and waits; a browser's terminal answers.
                # (Not once the session has ended: there is nothing left to answer.)
                for _ in range(0 if out["ended"] else out["data"].count("\x1b[6n")):
                    # The session may end between this read and the answer; that is fine here.
                    code, answer = call("terminal/write", {"id": session, "data": "\x1b[1;1R"}, browser, tailnet)
                    assert code == 200 or answer.get("reason") == "terminal_not_found", answer
                if all(t in seen for t in texts) or out["ended"]:
                    return seen, after, out["ended"]
            raise AssertionError(f"{texts!r} never appeared in {seen!r}")

        first = open_session()
        if windows:
            write(first, 'echo ("xenia-" + (40+2)); echo ("tok=" + $(if ($env:XENIA_WORKER_TOKEN) {"leaked"} else {"none"}))\r')
        else:
            write(first, 'echo "xenia-$((40+2))"; echo "tok=${XENIA_WORKER_TOKEN:-none}"\r')
        seen = read_until(first, "xenia-42", "tok=none")[0]
        # Another signed-in browser cannot read or type in this one's session.
        other = call("pairing/tailscale", {}, "", tailnet)[1]["token"]
        assert call("terminal/read", {"id": first, "after": 0}, other, tailnet)[1]["reason"] == "terminal_not_found"
        assert call("terminal/write", {"id": first, "data": "x"}, other, tailnet)[1]["reason"] == "terminal_not_found"
        # Why: the echoed command line itself contains the word "leaked" on Windows.
        assert "xenia-42" in seen and "tok=none" in seen and "tok=leaked" not in seen, seen
        until(lambda: "1 open" in cli("status").stdout, what="the machine to show the session")

        second = open_session()
        code, refused = call("terminal/open", {"node_id": "term"}, browser, tailnet)
        assert code == 409 and refused["reason"] == "terminal_limit", refused
        assert len(status(browser, tailnet)["open"]) == 2

        # Ended in the browser, and from the machine itself.
        assert call("terminal/end", {"id": first}, browser, tailnet)[0] == 200
        assert read_until(first, "\0")[2] == "ended_in_browser"
        assert cli("terminal", "end").returncode == 0
        assert read_until(second, "\0")[2] == "exited"
        until(lambda: "none open" in cli("status").stdout, what="the machine to show no session")
        assert call("terminal/write", {"id": first, "data": "x"}, browser, tailnet)[1]["reason"] == "terminal_not_found"

        # Metadata only: who, when and how it ended; nothing typed or shown.
        log = status(browser, tailnet)["log"]
        assert {e["end_reason"] for e in log} == {"ended_in_browser", "exited"} and all(e["opened_by"] == "tester@example.com" for e in log), log
        stored = sqlite3.connect(db_path).execute("SELECT * FROM terminal_sessions").fetchall()
        assert not any("xenia-42" in str(row) or "echo" in str(row) for row in stored), stored

        # The sign-in limit: 1 hour to 90 days or none, changed only with the same proof.
        assert call("terminal/settings", {"max_sign_in_age": 3600}, token)[0] == 403
        assert call("terminal/settings", {"max_sign_in_age": 60}, browser, tailnet)[0] == 400
        assert call("terminal/settings", {"max_sign_in_age": 3600}, browser, tailnet)[1]["sign_in_limit"] == 3600
        assert status(browser, tailnet)["sign_in_limit_changed"]["by"] == "tester@example.com"
        with sqlite3.connect(db_path) as db:
            db.execute("UPDATE paired_devices SET created=created-7200")
        code, refused = call("terminal/open", {"node_id": "term"}, browser, tailnet)
        assert code == 403 and refused["reason"] == "terminal_sign_in_too_old", refused
        code, fresh = call("pairing/tailscale", {}, "", tailnet)
        assert call("terminal/settings", {"max_sign_in_age": None}, fresh["token"], tailnet)[1]["sign_in_limit"] is None

        assert cli("terminal", "off").returncode == 0
        until(lambda: not status(browser, tailnet)["allowed_on_machine"], what="the machine to turn terminals off")
        print("Remote terminal: switch, Tailscale-only access, sign-in limit, two per node, ends, no credential in the shell, audit log: PASS")
    finally:
        (root / "stop").touch()
        for proc in reversed(procs[1:]):
            try:
                proc.wait(40)
            except subprocess.TimeoutExpired:
                proc.kill()
        procs[0].terminate()
        procs[0].wait(10)
