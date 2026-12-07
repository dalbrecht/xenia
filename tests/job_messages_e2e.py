"""Synthetic steer, queue and interrupt delivery through both interactive adapters; run after cargo build."""
import json, os, pathlib, socket, subprocess, tempfile, time, urllib.request, urllib.error

CLAUDE = r'''#!/usr/bin/env python3
import json, sys
def send(v): print(json.dumps(v), flush=True)
started = False
def reply(text):
    send({"type":"assistant","message":{"content":[{"type":"text","text":"heard: "+text}]}})
    send({"type":"result","subtype":"success","is_error":False,"result":text})
    send({"type":"system","subtype":"session_state_changed","state":"idle"})
for line in sys.stdin:
    v = json.loads(line)
    if v.get("type") == "control_request" and v["request"]["subtype"] == "initialize":
        send({"type":"control_response","response":{"request_id":"xenia-initialize","subtype":"success","response":{}}})
    elif v.get("type") == "control_request" and v["request"]["subtype"] == "interrupt":
        send({"type":"control_response","response":{"request_id":v["request_id"],"subtype":"success"}})
        send({"type":"result","subtype":"error_during_execution","is_error":True,"result":"interrupted"})
        send({"type":"system","subtype":"session_state_changed","state":"idle"})
    elif v.get("type") == "user":
        text = v["message"]["content"]
        if not started:
            started = True
            send({"type":"system","subtype":"init","session_id":"session-1"})
        send({"type":"system","subtype":"session_state_changed","state":"running"})
        if text != "hold":
            reply(text)
'''

CODEX = r'''#!/usr/bin/env python3
import json, os, sys
def send(v): print(json.dumps(v), flush=True)
turns = 0
turn = None
def finish(status):
    send({"method":"turn/completed","params":{"threadId":"t","turn":{"id":turn,"status":status}}})
for line in sys.stdin:
    r = json.loads(line); m = r.get("method")
    if m == "initialize": send({"id":r["id"],"result":{}})
    elif m == "thread/start":
        send({"id":r["id"],"result":{"thread":{"id":"t"},"cwd":os.getcwd(),"sandbox":{"type":"workspaceWrite"},"approvalPolicy":"on-request"}})
    elif m == "turn/start":
        turns += 1; turn = "turn-%d" % turns
        text = r["params"]["input"][0]["text"]
        send({"id":r["id"],"result":{"turn":{"id":turn}}})
        if text != "hold":
            send({"method":"item/completed","params":{"threadId":"t","turnId":turn,"item":{"id":"m","type":"agentMessage","text":"heard: "+text}}})
            finish("completed")
    elif m == "turn/steer":
        assert r["params"]["expectedTurnId"] == turn
        send({"id":r["id"],"result":{"turnId":turn}})
        send({"method":"item/completed","params":{"threadId":"t","turnId":turn,"item":{"id":"s","type":"agentMessage","text":"steered: "+r["params"]["input"][0]["text"]}}})
        finish("completed")
    elif m == "turn/interrupt":
        send({"id":r["id"],"result":{}})
        finish("interrupted")
'''

with tempfile.TemporaryDirectory(prefix="xenia-messages-") as tmp:
    root = pathlib.Path(tmp)
    repo = root/"projects"/"example"/"repo"; repo.mkdir(parents=True)
    subprocess.run(["git","init","-q",str(repo)],check=True)
    subprocess.run(["git","-C",str(repo),"-c","user.name=Test","-c","user.email=test@example.invalid","commit","--allow-empty","-qm","initial"],check=True)
    bindir = root/"bin"; bindir.mkdir()
    for name, body in (("claude", CLAUDE), ("codex", CODEX)):
        (bindir/name).write_text(body, encoding="utf-8"); (bindir/name).chmod(0o755)
    with socket.socket() as sock: sock.bind(("127.0.0.1",0)); port = sock.getsockname()[1]
    base = f"http://127.0.0.1:{port}"; token = "synthetic-messages-token-1234567"
    env = os.environ|{"XENIA_TOKEN":token,"XENIA_LISTEN":f"127.0.0.1:{port}","XENIA_DB":str(root/"db"),"GIT_CONFIG_GLOBAL":os.devnull,"GIT_CONFIG_NOSYSTEM":"1"}
    binary = os.environ.get("XENIA_TEST_BINARY","target/debug/xenia"); procs = []
    def req(path, body=None):
        r = urllib.request.Request(base+"/api/"+path, data=None if body is None else json.dumps(body).encode(), headers={"Authorization":"Bearer "+token,"Content-Type":"application/json"})
        with urllib.request.urlopen(r, timeout=4) as response: return json.load(response)
    def until(f, seconds=30):
        end = time.monotonic()+seconds
        while time.monotonic() < end:
            try:
                value = f()
                if value: return value
            except (OSError, StopIteration): pass
            time.sleep(.2)
        raise AssertionError("Timed out")
    def job(id): return next(j for j in req("state")["jobs"] if j["id"] == id)
    def ended(id): return until(lambda: (j := job(id))["state"] in ("succeeded","failed","canceled","unknown") and j)
    def output(id):
        text, before = "", None
        while True:
            page = req("output-page", {"id": id, "before": before})
            text = page["text"] + text
            if not page["has_more"]: return text
            before = page["next_before"]
    def messages(id): return req("messages/list", {"id": id})["messages"]
    def running(id): until(lambda: job(id)["state"] == "running" and "session_state_changed" in output(id) or "thread.started" in output(id))
    try:
        procs.append(subprocess.Popen([binary,"controller"],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)); until(lambda: req("state"))
        credential = req("workers/enroll",{"id":"test"})["token"]
        worker_env = env|{"XENIA_WORKER_TOKEN":credential,"XENIA_WORKER_DB":str(root/"worker.db"),"XENIA_CONTROLLER":base,"XENIA_NODE_ID":"test","XENIA_PROJECTS_ROOT":str(root/"projects"),"XENIA_CLAUDE_CONTROL":"1","XENIA_CODEX_APP_SERVER":"1","PATH":str(bindir)+os.pathsep+os.environ["PATH"]}
        procs.append(subprocess.Popen([binary,"worker"],env=worker_env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)); until(lambda: req("state")["nodes"])
        project = req("projects",{"name":"example","repository":"repo"})["id"]

        for runner in ("claude", "codex"):
            steered = req("jobs",{"project_id":project,"runner":runner,"prompt":"hold"})["id"]
            running(steered)
            assert req("messages/list",{"id":steered})["modes"] == ["steer","queue","interrupt"]
            queued = req("messages/send",{"id":steered,"body":"then write docs","mode":"queue"})
            req("messages/send",{"id":steered,"body":"focus on tests"})
            done = ended(steered)
            assert done["state"] == "succeeded", done
            text = output(steered)
            assert text.index('"mode":"steer"') < text.index('"mode":"queue"'), text
            assert "focus on tests" in text and "heard: then write docs" in text, text
            assert all(m["state"] == "delivered" for m in messages(steered)), messages(steered)
            print(f"{runner}: steer goes ahead of a queued message, which starts the next turn: PASS")

            stopped = req("jobs",{"project_id":project,"runner":runner,"prompt":"hold"})["id"]
            running(stopped)
            req("messages/send",{"id":stopped,"body":"stop and summarize","mode":"interrupt"})
            done = ended(stopped)
            assert done["state"] == "succeeded", done
            assert "heard: stop and summarize" in output(stopped), output(stopped)
            assert messages(stopped)[0]["state"] == "delivered"
            print(f"{runner}: interrupt stops the turn and sends the message as the next one: PASS")

        late = req("jobs",{"project_id":project,"runner":"claude","prompt":"quick"})["id"]
        ended(late)
        try: req("messages/send",{"id":late,"body":"too late"}); raise AssertionError("message accepted after the run")
        except urllib.error.HTTPError as error: assert error.code == 400
        print("A finished run refuses messages: PASS")
    finally:
        for p in reversed(procs):
            if p.poll() is None: p.terminate()
        for p in reversed(procs): p.wait(timeout=10)
