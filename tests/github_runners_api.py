"""GitHub runner reports and start/stop commands through a real worker; run after `cargo build`.

The fixture runner has no installed service, so the worker reports it and a start
request comes back failed with the reason, without touching any real service manager.
"""
import json, os, pathlib, socket, subprocess, tempfile, time, urllib.error, urllib.request

binary = str(pathlib.Path(os.environ.get("XENIA_TEST_BINARY", "target/debug/xenia.exe" if os.name == "nt" else "target/debug/xenia")).resolve())
with tempfile.TemporaryDirectory(prefix="xenia-github-runners-") as tmp:
    root = pathlib.Path(tmp)
    runner_dir = root / "actions-runner"
    runner_dir.mkdir()
    # The real runner writes .runner with a byte-order mark on Windows.
    (runner_dir / ".runner").write_text("﻿" + json.dumps({"agentName": "fixture-runner", "gitHubUrl": "https://github.com/example/repo"}), encoding="utf-8")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    admin = "synthetic-github-runners-admin-123"
    url = f"http://127.0.0.1:{port}/api/"
    env = os.environ | {"XENIA_TOKEN": admin, "XENIA_LISTEN": f"127.0.0.1:{port}", "XENIA_DB": str(root / "controller.db")}

    def api(path, body=None, token=admin, status=200, method=None):
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(url + path, data, {"Authorization": "Bearer " + token, "Content-Type": "application/json"}, method=method)
        try:
            with urllib.request.urlopen(req, timeout=5) as reply:
                assert reply.status == status, (path, reply.status)
                return json.load(reply)
        except urllib.error.HTTPError as error:
            text = error.read().decode()
            assert error.code == status, (path, error.code, text)
            return {"error": text}

    def until(check, seconds=60):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            try:
                value = check()
                if value:
                    return value
            except OSError:
                pass
            time.sleep(0.2)
        raise AssertionError("Timed out waiting for the worker")

    def node(listing, node_id):
        return next((n for n in listing["nodes"] if n["node_id"] == node_id), None)

    processes = []
    try:
        processes.append(subprocess.Popen([binary, "controller"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        until(lambda: api("state"))
        # A worker that lists no runners reports none, and cannot be asked to start one.
        bystander = api("workers/enroll", {"id": "bystander"})["token"]
        beat = {"id": "bystander", "name": "bystander", "capacity": 1, "runners": [], "instance_id": "i"}
        reply = api("heartbeat", beat | {"github_runners": "not a list"}, bystander)
        assert reply["ok"] and "list" in reply["github_runners_error"], reply
        api("github-runners", token=bystander, status=401, method="GET")
        refused = api("github-runners/control", {"node_id": "bystander", "runner": "fixture-runner", "action": "start"}, status=400)
        assert "XENIA_GITHUB_RUNNERS" in refused["error"], refused

        token = api("workers/enroll", {"id": "mini"})["token"]
        projects = root / "projects"
        projects.mkdir()
        log = (root / "worker.log").open("w")
        processes.append(subprocess.Popen([binary, "worker"], env=env | {
            "XENIA_CONTROLLER": url.removesuffix("/api/"), "XENIA_NODE_ID": "mini", "XENIA_WORKER_TOKEN": token,
            "XENIA_PROJECTS_ROOT": str(projects), "XENIA_WORKER_DB": str(root / "worker.db"),
            "XENIA_STOP_FILE": str(root / "stop"), "XENIA_CAPACITY": "1",
            "XENIA_GITHUB_RUNNERS": str(runner_dir) + os.pathsep + str(root / "missing-runner"),
        }, stdout=log, stderr=log))
        reported = until(lambda: (node(api("github-runners", method="GET"), "mini") or {}).get("runners"))
        assert [r["name"] for r in reported] == ["fixture-runner"], reported
        assert reported[0]["url"] == "https://github.com/example/repo"
        assert reported[0]["state"] in ("not_installed", "unknown"), reported

        api("github-runners/control", {"node_id": "mini", "runner": "fixture-runner", "action": "restart"}, status=400)
        command = api("github-runners/control", {"node_id": "mini", "runner": "fixture-runner", "action": "start"})["id"]
        busy = api("github-runners/control", {"node_id": "mini", "runner": "fixture-runner", "action": "stop"}, status=400)
        assert "already in progress" in busy["error"], busy

        def finished():
            commands = node(api("github-runners", method="GET"), "mini")["commands"]
            done = [c for c in commands if c["id"] == command and c["state"] in ("done", "failed")]
            return done[0] if done else None
        result = until(finished)
        assert result["state"] == "failed" and result["error"], result
        assert "timed out" not in result["error"] and "did not answer" not in result["error"], result
        (root / "stop").write_text("stop")
        processes[1].wait(timeout=30)
        log.close()
    finally:
        for process in processes:
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
print("GitHub runners API ok")
