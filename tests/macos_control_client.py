"""The macOS panel's control client against a real worker: status, pause, resume, rescan, not running."""
import json, os, pathlib, socket, subprocess, tempfile, time, urllib.request

with tempfile.TemporaryDirectory(prefix="xmc-") as tmp:
    root = pathlib.Path(tmp)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = "synthetic-macos-control-token-123456"
    url = f"http://127.0.0.1:{port}"
    binary = os.environ.get("XENIA_TEST_BINARY", "target/debug/xenia")
    env = os.environ | {"XENIA_TOKEN": token, "XENIA_LISTEN": f"127.0.0.1:{port}", "XENIA_DB": str(root / "controller.db")}
    home = root / "w"
    probe = root / "probe"
    build_env = os.environ | {"CLANG_MODULE_CACHE_PATH": str(root / "clang-cache")}
    subprocess.run(["swiftc", "-module-cache-path", str(root / "swift-cache"),
                    "apps/macos-worker/Sources/XeniaWorker/Services/ControlClient.swift",
                    "tests/macos_control_client.swift", "-o", str(probe)], env=build_env, check=True)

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

    probe_env = {k: v for k, v in os.environ.items() if not k.startswith("XENIA_")} | {"XENIA_WORKER_HOME": str(home)}

    def ask(command):
        return subprocess.run([str(probe), command], env=probe_env, capture_output=True, text=True, timeout=30)

    def node():
        return next(n for n in request("workspace", {"mode": "nodes"})["nodes"] if n["id"] == "mac")

    missing = ask("status")
    assert missing.returncode == 2 and "NOT_RUNNING" in missing.stdout, missing

    procs = [subprocess.Popen([binary, "controller"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)]
    try:
        until(lambda: request("state"))
        worker_token = request("workers/enroll", {"id": "mac"})["token"]
        (root / "projects").mkdir()
        worker_env = probe_env | {"XENIA_WORKER_TOKEN": worker_token, "XENIA_WORKER_DB": str(root / "worker.db"), "XENIA_STOP_FILE": str(root / "stop"), "XENIA_CONTROLLER": url, "XENIA_NODE_ID": "mac", "XENIA_NODE_NAME": "Studio", "XENIA_PROJECTS_ROOT": str(root / "projects")}
        procs.append(subprocess.Popen([binary, "worker"], env=worker_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        status = until(lambda: (r := ask("status")).returncode == 0 and json.loads(r.stdout))
        assert status["node"] == "mac" and status["name"] == "Studio" and status["paused"] is False and status["controller"] == url, status
        paused = json.loads(ask("pause").stdout)
        assert paused["paused"] is True, paused
        until(lambda: node()["paused"] == 1)
        assert json.loads(ask("resume").stdout)["paused"] is False
        until(lambda: node()["paused"] == 0)
        assert "Rescan" in json.loads(ask("rescan").stdout)["message"]
        refused = ask("format-disk")
        assert refused.returncode == 2 and "Unknown command" in refused.stdout, refused
        print("macOS panel control client: status, pause, resume, rescan, refusal and not running: PASS")
    finally:
        (root / "stop").touch()
        for proc in reversed(procs[1:]):
            try:
                proc.wait(15)
            except subprocess.TimeoutExpired:
                proc.kill()
        procs[0].terminate()
        procs[0].wait(10)
