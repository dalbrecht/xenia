"""The Windows background service for real: `worker adopt`, then `service install` starts the worker
from Task Scheduler, it connects to a controller as the adopted node, `service status` sees it, and
`service uninstall` stops it and removes both tasks.

Task Scheduler starts the worker without this script's environment, so it uses the real defaults:
%USERPROFILE%\\.xenia-worker and %LOCALAPPDATA%\\Xenia\\worker-service. Meant for a disposable CI
runner; it refuses to run where a pairing or a service already exists."""
import json, os, pathlib, socket, subprocess, sys, tempfile, time, urllib.request

if os.name != "nt":
    sys.exit("tests/windows_service.py needs Windows (Task Scheduler)")
worker_home = pathlib.Path(os.environ["USERPROFILE"]) / ".xenia-worker"
service_home = pathlib.Path(os.environ["LOCALAPPDATA"]) / "Xenia" / "worker-service"
# Earlier CI steps leave the worker home's control.json behind; only a pairing or a service counts.
for existing in (worker_home / "worker.json", worker_home / "credential", service_home):
    if existing.exists():
        sys.exit(f"{existing} exists; run this on a disposable machine only")

binary = str(pathlib.Path(os.environ.get("XENIA_TEST_BINARY", "target/debug/xenia.exe")).resolve())
with tempfile.TemporaryDirectory(prefix="xws-") as tmp:
    root = pathlib.Path(tmp)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = "synthetic-windows-service-token-12345"
    url = f"http://127.0.0.1:{port}"
    clean = {k: v for k, v in os.environ.items() if not k.startswith("XENIA_")}
    controller_env = clean | {"XENIA_TOKEN": token, "XENIA_LISTEN": f"127.0.0.1:{port}", "XENIA_DB": str(root / "controller.db")}
    projects = root / "projects"
    projects.mkdir()

    def request(path, body=None):
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(f"{url}/api/{path}", data, {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=5) as response:
            return json.load(response)

    def until(check, seconds=60, what="condition"):
        deadline = time.time() + seconds
        while time.time() < deadline:
            try:
                value = check()
                if value:
                    return value
            except OSError:
                pass
            time.sleep(0.5)
        raise AssertionError(f"timed out waiting for {what}")

    def engine(*args, stdin=None, env=None):
        result = subprocess.run([binary, *args], env=env or clean, input=stdin, capture_output=True, text=True, timeout=120)
        assert result.returncode == 0, (args, result.stdout, result.stderr)
        return result.stdout

    def node():
        return next((n for n in request("workspace", {"mode": "nodes"})["nodes"] if n["id"] == "pc"), None)

    def task_exists(name):
        return subprocess.run(["schtasks.exe", "/Query", "/TN", name], capture_output=True).returncode == 0

    controller = subprocess.Popen([binary, "controller"], env=controller_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    installed = False
    try:
        until(lambda: request("state"), what="the controller")
        worker_token = request("workers/enroll", {"id": "pc"})["token"]
        engine("worker", "adopt", "--controller", url, "--node-id", "pc", "--name", "Tray PC", stdin=worker_token + "\n")
        outcome = json.loads(engine("service", "install", env=clean | {"XENIA_PROJECTS_ROOT": str(projects)}))
        installed = True
        assert outcome["result"] == "installed" and outcome["to"], outcome
        saved = json.loads((worker_home / "worker.json").read_text())
        assert saved["stop_file"] == str(service_home / "stop") and saved["projects_root"] == str(projects), saved
        assert (service_home / "releases" / outcome["to"] / "xenia.exe").is_file()
        assert task_exists("Xenia Worker") and task_exists("Xenia Worker Updater")
        # Started by Task Scheduler, without this script's environment, as the adopted node.
        until(lambda: (n := node()) and n["last_seen"] > 0 and n["name"] == "Tray PC", 90, "the service's worker to connect")
        status = until(lambda: (s := json.loads(engine("service", "status")))["worker_running"] and s, what="service status to see the worker")
        assert status["installed"] == outcome["to"] and status["worker_version"] == outcome["to"], status
        again = subprocess.run([binary, "service", "install"], env=clean, capture_output=True, text=True, timeout=60)
        assert again.returncode != 0 and "already installed" in again.stderr, again
        gone = json.loads(engine("service", "uninstall"))
        installed = False
        assert gone["result"] == "uninstalled", gone
        assert not task_exists("Xenia Worker") and not task_exists("Xenia Worker Updater")
        assert json.loads(engine("service", "status"))["worker_running"] is False
        print("Windows background service: adopt, install, start from Task Scheduler, status, uninstall: PASS")
    finally:
        if installed:
            subprocess.run([binary, "service", "uninstall"], env=clean, capture_output=True, timeout=180)
        controller.terminate()
        controller.wait(10)
