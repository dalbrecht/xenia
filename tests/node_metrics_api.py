"""Host metrics in worker heartbeats and the admin read endpoint; run after `cargo build`."""
import json, os, pathlib, socket, subprocess, tempfile, time, urllib.error, urllib.request

with tempfile.TemporaryDirectory(prefix="xenia-node-metrics-") as tmp:
    root = pathlib.Path(tmp)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = "synthetic-metrics-test-token-123456"
    url = f"http://127.0.0.1:{port}/api/"
    env = os.environ | {"XENIA_TOKEN": token, "XENIA_LISTEN": f"127.0.0.1:{port}", "XENIA_DB": str(root / "controller.db")}
    binary = os.environ.get("XENIA_TEST_BINARY", "target/debug/xenia")
    def request(path, body=None, credential=token, method=None):
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(url + path, data, {"Authorization": "Bearer " + credential, "Content-Type": "application/json"}, method=method)
        with urllib.request.urlopen(req, timeout=3) as response:
            return json.load(response)
    def status(path, credential, expected):
        try:
            request(path, credential=credential)
            raise AssertionError("request unexpectedly succeeded")
        except urllib.error.HTTPError as error:
            assert error.code == expected, (error.code, expected)
    process = subprocess.Popen([binary, "controller"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            try:
                request("state"); break
            except OSError:
                time.sleep(.05)
        else:
            raise AssertionError("controller did not start")
        worker = request("workers/enroll", {"id": "mini"})["token"]
        sample = {"cpu_percent": 37.5, "load1": 2.5, "memory_used_bytes": 8 << 30, "memory_total_bytes": 16 << 30, "disk_free_bytes": 100 << 30, "disk_total_bytes": 500 << 30}
        beat = {"id": "mini", "name": "mini", "capacity": 2, "runners": ["codex"], "instance_id": "instance"}
        reply = request("heartbeat", beat | {"metrics": sample}, worker)
        assert reply["ok"] and "metrics_error" not in reply, reply
        # A bad sample is reported back but never fails the heartbeat.
        reply = request("heartbeat", beat | {"metrics": sample | {"cpu_percent": 140}}, worker)
        assert reply["ok"] and "cpu_percent" in reply["metrics_error"], reply
        # Heartbeats without metrics (older workers) still work.
        assert request("heartbeat", beat, worker)["ok"]
        # A second sample inside the spacing window is dropped, not duplicated.
        request("heartbeat", beat | {"metrics": sample | {"cpu_percent": 90}}, worker)
        status("node-metrics", worker, 401)
        listed = request("node-metrics", method="GET")
        assert listed["retention_seconds"] == 3600
        assert [n["node_id"] for n in listed["nodes"]] == ["mini"]
        samples = listed["nodes"][0]["samples"]
        assert len(samples) == 1 and samples[0]["cpu_percent"] == 37.5 and samples[0]["load1"] == 2.5, samples
        assert samples[0]["disk_total_bytes"] == 500 << 30
    finally:
        process.terminate()
        process.wait(timeout=5)
print("node metrics API ok")
