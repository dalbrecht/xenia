"""Learned skills end to end: a run proposes, a person approves, the next run gets it. Run after cargo build."""
import os, subprocess, tempfile, pathlib, socket, urllib.request, json, time, shutil
os.environ['GIT_CONFIG_GLOBAL']=os.devnull
os.environ['GIT_CONFIG_NOSYSTEM']='1'
binary=os.path.abspath(os.environ.get('XENIA_TEST_BINARY','target/debug/xenia'))
root=pathlib.Path(tempfile.mkdtemp(prefix='xenia-skills-')); repo=root/'projects'/'example'/'repo'; repo.mkdir(parents=True); bindir=root/'bin'; bindir.mkdir()
subprocess.run(['git','init','-q',str(repo)],check=True); subprocess.run(['git','-C',str(repo),'-c','user.name=Test','-c','user.email=test@example.invalid','commit','--allow-empty','-qm','initial'],check=True)
# A synthetic Codex: "learn" proposes a skill, "use" reports which learned skills it can see and refines one.
runner=bindir/'codex'; runner.write_text(r'''#!/bin/sh
prompt=$(cat)
case "$prompt" in *"Learned skills:"*) echo "SAW-SKILL-INSTRUCTIONS";; esac
case "$prompt" in
 *learn*)
  test -f .claude/skills/xenia-propose-skill/SKILL.md && test -f .agents/skills/xenia-propose-skill/SKILL.md && echo "SAW-PROPOSE-SKILL"
  mkdir -p .xenia/skill-proposals/release-build
  printf -- '---\nname: release-build\ndescription: Use when a release build fails on a clean checkout\nreason: The build needs the web assets first\n---\n## Procedure\n1. npm ci\n2. cargo build --release\n' > .xenia/skill-proposals/release-build/SKILL.md
  mkdir -p .xenia/skill-proposals/leaky
  printf -- '---\nname: leaky\ndescription: Use never\n---\nexport TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123\n' > .xenia/skill-proposals/leaky/SKILL.md
  ;;
 *use*)
  for f in .claude/skills/xenia-release-build/SKILL.md .agents/skills/xenia-release-build/SKILL.md; do test -f "$f" && echo "SKILL-FILE $f"; done
  grep -q "cargo build --release" .agents/skills/xenia-release-build/SKILL.md && echo "SKILL-BODY-OK"
  mkdir -p .xenia/skill-proposals/release-build
  sed 's/2. cargo build --release/2. cargo build --release --locked/' .claude/skills/xenia-release-build/SKILL.md > .xenia/skill-proposals/release-build/SKILL.md
  echo change > change.txt
  git add -A && git -c user.name=T -c user.email=t@example.invalid commit -qm change && echo "COMMITTED"
  git show --stat --name-only HEAD | grep -E "xenia|skills" && echo "LEAKED-INTO-COMMIT"
  ;;
esac
echo '{"type":"item.completed","item":{"type":"agent_message","text":"done"}}'
'''); runner.chmod(0o755)
sock=socket.socket();sock.bind(('127.0.0.1',0));port=sock.getsockname()[1];sock.close(); url=f'http://127.0.0.1:{port}';token='synthetic-test-token-1234567890'
env=os.environ|{'XENIA_TOKEN':token,'XENIA_LISTEN':f'127.0.0.1:{port}','XENIA_DB':str(root/'db')};procs=[]
def req(path, body=None):
 data=None if body is None else json.dumps(body).encode(); r=urllib.request.Request(url+'/api/'+path,data,{'Authorization':'Bearer '+token,'Content-Type':'application/json'}); return json.load(urllib.request.urlopen(r,timeout=3))
def until(test,sec=20):
 end=time.time()+sec
 while time.time()<end:
  try:
   v=test()
   if v:return v
  except Exception: pass
  time.sleep(.2)
 raise RuntimeError('timed out')
def run(prompt):
 job=req('jobs',{'project_id':project,'runner':'codex','prompt':prompt})['id']
 until(lambda:next(j for j in req('state')['jobs'] if j['id']==job)['state'] in ('succeeded','failed'))
 state=next(j for j in req('state')['jobs'] if j['id']==job)
 assert state['state']=='succeeded',state
 return job,req('outputs',{'ids':[job]})[job]
try:
 procs.append(subprocess.Popen([binary,'controller'],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)); until(lambda:req('state'))
 worker_token=req('workers/enroll',{'id':'test'})['token']
 project=req('projects',{'name':'example','repository':'repo'})['id']
 env=env|{'XENIA_WORKER_TOKEN':worker_token,'XENIA_WORKER_DB':str(root/'worker.db'),'XENIA_CONTROLLER':url,'XENIA_NODE_ID':'test','XENIA_PROJECTS_ROOT':str(root/'projects'),'XENIA_PUSH_AGENT_BRANCHES':'0','PATH':str(bindir)+':'+os.environ['PATH']}
 procs.append(subprocess.Popen([binary,'worker'],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)); until(lambda:req('state')['nodes'])
 first,output=run('learn something')
 assert 'SAW-SKILL-INSTRUCTIONS' not in output and 'SAW-PROPOSE-SKILL' in output,output
 print('a typed prompt stays unchanged and the run finds the propose skill: PASS')
 skills=until(lambda:(lambda v:v if v['proposals'] else None)(req('skills')))
 assert skills['skills']==[] and len(skills['proposals'])==1,skills
 proposal=skills['proposals'][0]
 assert proposal['name']=='release-build' and proposal['job_id']==first and proposal['base_version'] is None and proposal['reason'].startswith('The build'),proposal
 print('a proposal waits for review and a secret-bearing one is refused: PASS')
 _,output=run('use before approval')
 assert 'SKILL-FILE' not in output,output
 print('nothing reaches a run before approval: PASS')
 approved=req('skills/decide',{'id':proposal['id'],'decision':'approve'})
 assert approved['version']==1,approved
 second,output=run('use after approval')
 assert 'SKILL-FILE .claude/skills/xenia-release-build/SKILL.md' in output and 'SKILL-FILE .agents/skills/xenia-release-build/SKILL.md' in output and 'SKILL-BODY-OK' in output,output
 assert 'COMMITTED' in output and 'LEAKED-INTO-COMMIT' not in output,output
 diff=until(lambda:(lambda d:d if d.get('available') else None)(req('diff',{'id':second})))
 assert [f['path'] for f in diff['files']]==['change.txt'],diff['files']
 print('an approved skill reaches Claude Code and Codex, and never a commit or the review diff: PASS')
 refined=until(lambda:next((p for p in req('skills')['proposals'] if p['job_id']==second),None))
 assert refined['base_version']==1 and '--locked' in refined['body'] and 'Learned skill, version' not in refined['body'],refined
 assert refined['current']['version']==1 and refined['stale'] is False,refined
 assert req('skills/decide',{'id':refined['id'],'decision':'approve'})['version']==2
 skill=req('skills')['skills'][0]; assert skill['version']==2 and skill['uses']>=1,skill
 assert len(req('skills/history',{'id':skill['id']})['versions'])==2
 print('a run refines a skill it used, with provenance: PASS')
 req('skills/retire',{'id':skill['id']})
 _,output=run('use after retire')
 assert 'SKILL-FILE' not in output,output
 print('a retired skill stops reaching runs: PASS')
finally:
 for p in reversed(procs):p.terminate()
 for p in procs:
  try:p.wait(timeout=5)
  except Exception:p.kill()
 shutil.rmtree(root,ignore_errors=True)
