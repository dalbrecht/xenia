"""`xenia worker status|pause|resume|rescan|allow|block|queue|adopt` against a real worker; run after `cargo build`."""
import json, os, pathlib, socket, sqlite3, subprocess, tempfile, time, urllib.request

with tempfile.TemporaryDirectory(prefix="xwc-") as tmp:
    root = pathlib.Path(tmp)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = "synthetic-worker-control-token-123456"
    url = f"http://127.0.0.1:{port}"
    binary = os.environ.get("XENIA_TEST_BINARY", "target/debug/xenia")
    env = os.environ | {"XENIA_TOKEN": token, "XENIA_LISTEN": f"127.0.0.1:{port}", "XENIA_DB": str(root / "controller.db")}
    home = root / "w"

    def request(path, body=None):
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(f"{url}/api/{path}", data, {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=5) as response:
            return json.load(response)

    def until(check, seconds=30):
        deadline = time.time() + seconds
        while time.time() < deadline:
            try:
                value = check()
                if value:
                    return value
            except OSError:
                pass
            time.sleep(0.2)
        raise AssertionError("timed out")

    def cli(*args):
        return subprocess.run([binary, "worker", *args], env=worker_env, capture_output=True, text=True, timeout=30)

    def node():
        return next(n for n in request("workspace", {"mode": "nodes"})["nodes"] if n["id"] == "ctl")

    procs = [subprocess.Popen([binary, "controller"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)]
    try:
        until(lambda: request("state"))
        worker_token = request("workers/enroll", {"id": "ctl"})["token"]
        (root / "projects").mkdir()
        worker_env = {k: v for k, v in env.items() if not k.startswith("XENIA_ALLOW")} | {"XENIA_WORKER_HOME": str(home), "XENIA_WORKER_TOKEN": worker_token, "XENIA_WORKER_DB": str(root / "worker.db"), "XENIA_STOP_FILE": str(root / "stop"), "XENIA_CONTROLLER": url, "XENIA_NODE_ID": "ctl", "XENIA_PROJECTS_ROOT": str(root / "projects")}

        # Nothing running yet: the CLI says how to start it.
        idle = cli("status")
        assert idle.returncode != 0 and "No worker is running" in idle.stderr, idle

        # Local policy lives in worker.json; the first allow starts a list.
        blocked = cli("block", "monti")
        assert blocked.returncode != 0 and "xenia worker allow" in blocked.stderr, blocked
        allowed = cli("allow", "monti")
        assert allowed.returncode == 0 and "now only the listed ones" in allowed.stdout, allowed
        assert json.loads((home / "worker.json").read_text())["policy"]["allowed_projects"] == ["monti"]

        # The saved maximum sets how many runs the worker takes at once.
        saved = json.loads((home / "worker.json").read_text()); saved["policy"]["max_workers"] = 3
        (home / "worker.json").write_text(json.dumps(saved))
        procs.append(subprocess.Popen([binary, "worker"], env=worker_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        status = until(lambda: (r := cli("status")).returncode == 0 and r)
        assert "Node:        ctl (ctl)" in status.stdout and "taking work" in status.stdout and "Allowed:     monti" in status.stdout and "Running:     0 of 3" in status.stdout, status.stdout
        if os.name != "nt":
            assert oct((home / "control.sock").stat().st_mode & 0o777) == "0o600"
        until(lambda: json.loads(node()["policy"]).get("projects") == ["monti"])
        assert node()["capacity"] == 3, node()

        # A change made while it runs is picked up without a restart and reaches the controller.
        added = cli("allow", "xenia")
        assert "picked up the change" in added.stdout, added
        until(lambda: json.loads(node()["policy"]).get("projects") == ["monti", "xenia"])

        # Pause reaches the controller and survives a restart.
        paused = cli("pause")
        assert paused.returncode == 0 and "Paused" in paused.stdout, paused
        until(lambda: node()["paused"] == 1)
        assert (home / "paused").exists()
        # Stop it the supported way (the stop file releases its lease), then start it again.
        (root / "stop").touch(); procs[1].wait(30); (root / "stop").unlink()
        procs[1] = subprocess.Popen([binary, "worker"], env=worker_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        until(lambda: (r := cli("status")).returncode == 0 and "paused" in r.stdout)
        resumed = cli("resume")
        assert "Resumed" in resumed.stdout, resumed
        until(lambda: node()["paused"] == 0)

        # Queues: set from the machine, shown on the controller, refused past the machine's ceiling.
        checkout = root / "projects" / "monti" / "app"
        checkout.mkdir(parents=True)
        git = {"cwd": checkout, "check": True, "capture_output": True}
        subprocess.run(["git", "init", "-q"], **git)
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "--allow-empty", "-m", "init"], **git)
        monti = request("projects", {"name": "monti", "repository": "app"})["id"]
        request("projects", {"name": "jesinia", "repository": "app"})
        def queue_line(name):
            out = cli("status").stdout
            return next((line for line in out.splitlines() if line.startswith(f"  {name} ")), "")
        until(lambda: queue_line("monti") and "not checked out" not in queue_line("monti"))
        assert "blocked on this machine" in queue_line("jesinia"), queue_line("jesinia")
        queued = cli("queue", "monti", "auto")
        assert queued.returncode == 0 and "Auto" in queued.stdout, queued
        def cell():
            grid = request("nodes/queues", {})
            return next(c for c in grid["cells"] if c["node_id"] == "ctl" and c["project_id"] == monti)
        until(lambda: cell()["mode"] == "auto" and cell()["updated_by"] == "machine")
        until(lambda: queue_line("monti").endswith("(picks up ready tickets)"))
        refused = cli("queue", "jesinia", "on")
        assert refused.returncode != 0 and "xenia worker allow jesinia" in refused.stderr, refused
        # A change made on the controller shows on the machine.
        request("nodes/queue", {"node_id": "ctl", "project_id": monti, "mode": "off"})
        until(lambda: queue_line("monti").endswith("Off"))
        assert cli("queue", "monti").returncode != 0

        # The desktop app hands its pairing to the background service: same node, its permissions.
        adopted_home = root / "adopted"
        adopted_token = request("workers/enroll", {"id": "adopted"})["token"]
        adopt_env = {k: v for k, v in env.items() if not k.startswith("XENIA_")} | {"XENIA_WORKER_HOME": str(adopted_home), "XENIA_ALLOWED_PROJECTS": "monti", "XENIA_CAPACITY": "2"}
        app_db = root / "app-worker.db"
        db = sqlite3.connect(app_db)
        db.execute("CREATE TABLE handover_marker(note TEXT)")
        db.execute("INSERT INTO handover_marker VALUES('from the app')")
        db.commit(); db.close()
        adopt = subprocess.run([binary, "worker", "adopt", "--controller", url, "--node-id", "adopted", "--name", "Adopted Mac", "--database", str(app_db)], env=adopt_env, input=adopted_token + "\n", capture_output=True, text=True, timeout=30)
        assert adopt.returncode == 0, adopt
        saved_adopted = json.loads((adopted_home / "worker.json").read_text())
        assert saved_adopted["node_id"] == "adopted" and saved_adopted["policy"]["allowed_projects"] == ["monti"], saved_adopted
        db = sqlite3.connect(adopted_home / "worker.db")
        assert db.execute("SELECT note FROM handover_marker").fetchone() == ("from the app",)
        db.close()
        if os.name != "nt":
            assert oct((adopted_home / "credential").stat().st_mode & 0o777) == "0o600"
        service_env = {k: v for k, v in env.items() if not k.startswith("XENIA_")} | {"XENIA_WORKER_HOME": str(adopted_home), "XENIA_PROJECTS_ROOT": str(root / "projects"), "XENIA_STOP_FILE": str(root / "stop-adopted")}
        procs.append(subprocess.Popen([binary, "worker"], env=service_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        adopted = until(lambda: next((n for n in request("workspace", {"mode": "nodes"})["nodes"] if n["id"] == "adopted" and n["last_seen"] > 0 and n["name"] == "Adopted Mac"), None))
        assert adopted["name"] == "Adopted Mac" and json.loads(adopted["policy"])["projects"] == ["monti"] and adopted["capacity"] == 2, adopted
        other = subprocess.run([binary, "worker", "adopt", "--controller", url, "--node-id", "someone-else"], env=adopt_env, input=adopted_token + "\n", capture_output=True, text=True, timeout=30)
        assert other.returncode != 0 and "already paired as adopted" in other.stderr, other
        (root / "stop-adopted").touch()

        rescan = cli("rescan")
        assert rescan.returncode == 0, rescan
        assert cli("bogus").returncode != 0
        print("Worker control: status, pause across restart, resume, rescan, allow, block, queue and adopt: PASS")
    finally:
        for proc in reversed(procs):
            proc.terminate()
            try:
                proc.wait(10)
            except subprocess.TimeoutExpired:
                proc.kill()
