"""`xenia worker status|pause|resume|rescan|allow|block` against a real worker; run after `cargo build`."""
import json, os, pathlib, socket, subprocess, tempfile, time, urllib.request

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

        rescan = cli("rescan")
        assert rescan.returncode == 0, rescan
        assert cli("bogus").returncode != 0
        print("Worker control: status, pause across restart, resume, rescan, allow and block: PASS")
    finally:
        for proc in reversed(procs):
            proc.terminate()
            try:
                proc.wait(10)
            except subprocess.TimeoutExpired:
                proc.kill()
