"""Machine inventory from a real worker, the admin read endpoint and rescans; run after `cargo build`."""
import json, os, pathlib, socket, subprocess, sys, tempfile, time, urllib.error, urllib.request

with tempfile.TemporaryDirectory(prefix="xenia-node-inventory-") as tmp:
    root = pathlib.Path(tmp)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = "synthetic-inventory-test-token-123456"
    url = f"http://127.0.0.1:{port}"
    binary = os.environ.get("XENIA_TEST_BINARY", "target/debug/xenia")
    env = os.environ | {"XENIA_TOKEN": token, "XENIA_LISTEN": f"127.0.0.1:{port}", "XENIA_DB": str(root / "controller.db")}

    def request(path, body=None, credential=token):
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(f"{url}/api/{path}", data, {"Authorization": "Bearer " + credential, "Content-Type": "application/json"})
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

    # A projects root with one checkout whose remote carries a credential.
    projects = root / "projects"
    repo = projects / "sample" / "app"
    repo.mkdir(parents=True)
    git = lambda *args: subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True)
    git("init", "-q", "-b", "main")
    git("-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init")
    git("remote", "add", "origin", "https://someone:ghp_secretvalue@example.com/org/app.git")
    (repo / "untracked.txt").write_text("x")

    procs = [subprocess.Popen([binary, "controller"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)]
    try:
        until(lambda: request("state"))
        worker_token = request("workers/enroll", {"id": "inv"})["token"]
        worker_env = env | {"XENIA_WORKER_TOKEN": worker_token, "XENIA_WORKER_DB": str(root / "worker.db"), "XENIA_STOP_FILE": str(root / "stop"), "XENIA_CONTROLLER": url, "XENIA_NODE_ID": "inv", "XENIA_PROJECTS_ROOT": str(projects)}
        procs.append(subprocess.Popen([binary, "worker"], env=worker_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))

        # The worker token cannot read inventories.
        try:
            request("nodes/inventory", {"node_id": "inv"}, worker_token)
            raise AssertionError("worker read the inventory")
        except urllib.error.HTTPError as error:
            assert error.code == 401, error.code

        first = until(lambda: (r := request("nodes/inventory", {"node_id": "inv"}))["inventory"] and r)
        inventory = first["inventory"]
        assert inventory["version"] == 1 and inventory["machine"]["os"] == sys.platform.replace("darwin", "macos").replace("win32", "windows").replace("linux", "linux"), inventory["machine"]
        assert any(t["name"] == "Git" and t["version"] for t in inventory["tools"]), inventory["tools"]
        repos = inventory["repositories"]
        assert repos == [{"project": "sample", "repository": "app", "remote": "https://example.com/org/app.git", "branch": "main", "changed_files": 1, "ahead": None, "behind": None, "usable": True}], repos
        assert "ghp_secretvalue" not in json.dumps(first)

        # A rescan is answered with a fresh report even though nothing changed.
        requested = request("nodes/rescan", {"node_id": "inv"})["requested_at"]
        assert request("nodes/inventory", {"node_id": "inv"})["rescan_requested_at"] == requested
        answered = until(lambda: (r := request("nodes/inventory", {"node_id": "inv"}))["rescan_requested_at"] is None and r)
        assert answered["reported_at"] >= requested, answered
        try:
            request("nodes/rescan", {"node_id": "ghost"})
            raise AssertionError("rescan of an unknown node succeeded")
        except urllib.error.HTTPError as error:
            assert error.code == 400, error.code
    finally:
        (root / "stop").touch()
        for process in reversed(procs):
            process.terminate()
            process.wait(timeout=10)
print("node inventory API ok")
