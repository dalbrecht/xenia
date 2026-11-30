"""Always-on lifecycle with real controller/worker processes and a synthetic CLI.

No model requests, real credentials or existing projects are used.
"""
import json
import os
import pathlib
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
import uuid


def until(fn, seconds=35):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            value = fn()
            if value:
                return value
        except (OSError, StopIteration):
            pass
        time.sleep(.1)
    raise AssertionError("Timed out waiting for always-on lifecycle")


with tempfile.TemporaryDirectory(prefix="xenia-always-on-") as directory:
    root = pathlib.Path(directory)
    repo = root / "projects" / "example" / "repo"
    repo.mkdir(parents=True)
    subprocess.run(["git", "init", "-q", str(repo)], check=True)
    subprocess.run(["git", "-C", str(repo), "-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-qm", "initial"], check=True)
    binary = str(pathlib.Path(os.environ.get("XENIA_TEST_BINARY", "target/debug/xenia")).resolve())
    bindir = root / "bin"
    bindir.mkdir()
    runner = bindir / "codex"
    runner.write_text('''#!/usr/bin/env python3
import json, os, pathlib, subprocess, sys, time
prompt=sys.stdin.read()
assert 'XENIA_WORKER_TOKEN' not in os.environ and 'XENIA_TOKEN' not in os.environ
assert 'XENIA_RUN_TOKEN' not in os.environ and 'XENIA_RUN_CONTROLLER' not in os.environ
assert 'XENIA_RUN_DIRECTORY' in os.environ
if 'deadline-probe' in prompt: time.sleep(60); sys.exit(1)
def tool(action, **body):
 body.update(action=action)
 if action!='memory.read': body['request_id']=action+'-'+str(len(body))
 result=subprocess.check_output([os.environ['TEST_ENGINE'],'agent-tool'],input=json.dumps(body).encode())
 return json.loads(result)
memory=tool('memory.read')
progress=next((m for m in memory if m['key']=='progress'),None)
phase=progress['body'] if progress else ''
print(json.dumps({'type':'thread.started','thread_id':'synthetic-always-on-session'}),flush=True)
if not phase:
 tool('memory.write',key='progress',body='CI pending',version=0)
 tool('timer.create',due=int(time.time())+2,payload={'message':'Check CI again'})
elif phase=='CI pending':
 assert 'resume' in sys.argv
 tool('memory.write',key='progress',body='Needs decision',version=1)
 tool('wait',kind='approval',details={'action':'Continue investigating failed CI','scope':'this task only'},expires_seconds=3600)
else:
 assert 'answer' in prompt and 'true' in prompt
 tool('memory.write',key='progress',body='CI recovered; finished',version=2)
 tool('send',body='CI recovered; changes are ready for review')
 tool('complete')
pathlib.Path('run-marker.txt').write_text(phase or 'initial')
print(json.dumps({'type':'item.completed','item':{'type':'agent_message','text':'run finished'}}),flush=True)
''')
    runner.chmod(0o755)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    base = f"http://127.0.0.1:{port}"
    admin = "synthetic-always-on-admin-token"
    env = os.environ | {"XENIA_TOKEN": admin, "XENIA_DB": str(root / "controller.db"), "XENIA_LISTEN": f"127.0.0.1:{port}"}
    controller = worker = None
    log = open(root / "runtime.log", "w+")

    def api(path, body=None, credential=admin):
        request = urllib.request.Request(base + "/api/" + path, data=None if body is None else json.dumps(body).encode(), headers={"Authorization": "Bearer " + credential, "Content-Type": "application/json"})
        with urllib.request.urlopen(request, timeout=5) as response:
            return json.load(response)

    def start_controller():
        process = subprocess.Popen([binary, "controller"], env=env, stdout=log, stderr=log)
        until(lambda: api("agents/list", {}))
        return process

    def rejected(path, body, credential=admin):
        try:
            api(path, body, credential)
            raise AssertionError("Unexpectedly accepted " + path)
        except urllib.error.HTTPError as error:
            assert error.code in (400, 401, 403), (path, error.code)

    def task_status(agent, task):
        return next(t for t in api("agents/tasks", {"agent_id": agent}) if t["id"] == task)

    try:
        controller = start_controller()
        credential = api("workers/enroll", {"id": "worker"})["token"]
        worker_env = env | {"PATH": str(bindir) + os.pathsep + os.environ["PATH"], "TEST_ENGINE": binary, "XENIA_WORKER_TOKEN": credential, "XENIA_NODE_ID": "worker", "XENIA_PROJECTS_ROOT": str(root / "projects"), "XENIA_CONTROLLER": base, "XENIA_WORKER_DB": str(root / "worker.db"), "XENIA_STOP_FILE": str(root / "worker-stop")}
        worker = subprocess.Popen([binary, "worker"], env=worker_env, stdout=log, stderr=log)
        project = api("projects", {"name": "example", "repository": "repo"})["id"]
        agent = api("agents/create", {"project_id": project, "runner": "codex", "name": "CI watcher", "instructions": "Watch CI using timers; ask before investigating failures", "policy": {"min_wake_seconds": 1}})["id"]
        task_request = {"agent_id": agent, "objective": "Watch the change through CI", "request_id": str(uuid.uuid4())}
        task = api("agents/task", task_request)["id"]
        assert api("agents/task", task_request)["id"] == task
        until(lambda: task_status(agent, task)["state"] == "waiting")
        detail = api("agents/detail", {"id": task})
        assert len(detail["runs"]) == 2, detail
        assert detail["memory"][0]["body"] == "Needs decision"
        assert len({r["session_id"] for r in detail["runs"]}) == 1
        waiting = detail["waits"][0]
        # Waiting is durable and no longer occupies a worker slot.
        assert api("workspace", {"mode": "nodes"})["nodes"][0]["occupied"] == 0
        (root / "worker-stop").touch()
        worker.wait(timeout=15)
        (root / "worker-stop").unlink()
        worker = subprocess.Popen([binary, "worker"], env=worker_env, stdout=log, stderr=log)
        until(lambda: api("workspace", {"mode": "nodes"})["nodes"][0]["last_seen"] > 0)
        assert api("agents/detail", {"id": task})["waits"][0]["id"] == waiting["id"]
        controller.terminate()
        controller.wait(timeout=5)
        controller = start_controller()
        assert api("agents/detail", {"id": task})["waits"][0]["id"] == waiting["id"]
        rejected("agents/answer", {"id": waiting["id"], "answer": True}, credential)
        api("agents/answer", {"id": waiting["id"], "answer": True})
        api("agents/answer", {"id": waiting["id"], "answer": True})
        rejected("agents/answer", {"id": waiting["id"], "answer": False})
        until(lambda: task_status(agent, task)["state"] == "completed")
        detail = api("agents/detail", {"id": task})
        assert len(detail["runs"]) == 3 and detail["memory"][0]["version"] == 3, detail
        assert all(event["state"] == "done" for event in detail["events"])
        outcomes = [m for m in api("agents/outbox", {}) if m["kind"] == "outcome"]
        assert len(outcomes) == 1
        api("agents/ack", {"id": outcomes[0]["id"]})
        assert not [m for m in api("agents/outbox", {}) if m["kind"] == "outcome"]
        assert not (repo / "run-marker.txt").exists()
        assert not list(root.rglob(".xenia-tools-*")), "Task-tool bridge directory leaked after completion"
        print("Timer wake, portable progress, same-session continuation, durable approval after restart, released capacity and exactly one outcome: PASS")

        # Scope and ingestion deduplication without dispatching another provider run.
        api("agents/pause", {"id": agent, "paused": True})
        second = api("agents/task", {"agent_id": agent, "objective": "Wait for CI event", "request_id": str(uuid.uuid4())})["id"]
        source = api("agents/source", {"agent_id": agent, "name": "CI"})
        event = {"task_id": second, "source_id": "delivery-1", "payload": {"state": "green"}}
        first = api("agent-events", event, source["token"])
        assert api("agent-events", event, source["token"])["id"] == first["id"]
        rejected("agent-events", event | {"payload": "changed"}, source["token"])
        rejected("agents/list", {}, source["token"])
        rejected("agent-tool", {"action": "memory.read"}, source["token"])
        api("agents/revoke-source", {"id": source["id"]})
        rejected("agent-events", event, source["token"])
        api("agents/cancel-task", {"id": second})
        print("Scoped source credentials, conflicting replay rejection, revocation and cancellation: PASS")

        deadline_agent = api("agents/create", {"project_id": project, "runner": "codex", "name": "Deadline", "instructions": "deadline-probe", "policy": {"run_timeout_seconds": 5, "min_wake_seconds": 1}})["id"]
        deadline_task = api("agents/task", {"agent_id": deadline_agent, "objective": "deadline-probe", "request_id": str(uuid.uuid4())})["id"]
        until(lambda: task_status(deadline_agent, deadline_task)["state"] == "blocked", 25)
        assert api("agents/detail", {"id": deadline_task})["runs"][0]["state"] == "failed"
        print("Worker independently enforces run deadline and blocks automatic retry: PASS")
    except BaseException:
        log.flush()
        log.seek(0)
        print(log.read())
        raise
    finally:
        for process in [worker, controller]:
            if process and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
        log.close()
