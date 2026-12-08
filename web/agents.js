// Durable agent controls, using the existing authenticated API and page chrome.
const AgentUI = (() => {
  let data = {agents:[], tasks:[], messages:[], workers:[], pickup:[], skills:{skills:[],proposals:[]}}, activeAgent = null, activeTask = null;
  let details = null, before = null, pages = [], taskBefore = null, taskPages = [], detailBefore = null, detailPages = [], attentionBefore = null, attentionPages = [];
  let sourceSecret = null, mutations = 0, holdUntil = 0;
  let sources = [], generation = 0, request = 0, shownMachines = [];
  const handles = mode => mode === 'agents' || mode === 'attention';
  const e = value => escapeHtml(value);
  const parse = value => typeof value === 'string' ? JSON.parse(value) : value;
  const date = value => new Date(value * 1000).toLocaleString();
  function reset() { generation++; request++; data={agents:[],tasks:[],messages:[],workers:[],pickup:[],skills:{skills:[],proposals:[]}};activeAgent=null;activeTask=null;details=null;before=null;pages=[];taskBefore=null;taskPages=[];detailBefore=null;detailPages=[];attentionBefore=null;attentionPages=[];sources=[];sourceSecret=null; }
  async function refresh(mode) {
    const current=++request, gen=generation;
    const listed=await api('agents/list',{before,selected:activeAgent});
    if(gen!==generation||current!==request)return;
    if(listed.pinned)listed.agents.push(listed.pinned);
    if(activeAgent&&!listed.agents.some(a=>a.id===activeAgent)){activeAgent=null;activeTask=null;details=null;}
    activeAgent ||= listed.agents[0]?.id || null;
    const [tasks,messages,newSources,{agents:workers,projects:pickup},skills] = await Promise.all([
      activeAgent ? api('agents/tasks',{agent_id:activeAgent,before:taskBefore}) : [],
      api('agents/outbox',{before:attentionBefore}),
      activeAgent ? api('agents/sources',{agent_id:activeAgent}) : [],
      mode==='agents' ? api('worker-agents') : {agents:data.workers,projects:data.pickup},
      api('skills')
    ]);
    const detail=activeTask ? await api('agents/detail',{id:activeTask,before:detailBefore}) : null;
    if(gen!==generation||current!==request||!handles(view))return;
    const next={...listed,tasks,messages,workers,pickup,skills}; const machines=(state.nodes||[]).map(n=>[n.id,n.name]);const changed=JSON.stringify([data,details,sources,shownMachines])!==JSON.stringify([next,detail,newSources,machines]);shownMachines=machines;
    data=next;details=detail;sources=newSources;
    if(changed||!$('#content [data-agent-surface]'))renderWhenNotEditing();
  }
  function pager(type, more, history) {
    return `<div class="actions"><button class="secondary" data-aon-page="${type}:older" ${more?'':'disabled'}>Older</button><button class="secondary" data-aon-page="${type}:newer" ${history.length?'':'disabled'}>Newer</button><button class="secondary" data-aon-page="${type}:latest">Latest</button></div>`;
  }
  function taskDetail() {
    if(!details||!activeTask)return '';
    const task=details.task||data.tasks.find(t=>t.id===activeTask);
    return `<section class="project-card agent-task"><h3>${e(task?.objective || 'Task details')}</h3><p>${status(task?.state || 'idle')} ${e(task?.blocker || '')}</p>
      <div class="actions"><button class="secondary" data-aon="fresh">Start fresh session</button><button class="secondary" data-aon="cancel">Cancel task</button></div>
      <p class="form-help">Fresh sessions reload saved progress into a new worktree. Resolve uncertain execution first. Runner tool approvals keep a live process; task questions below release capacity between runs.</p>
      ${details.waits.map(w=>`<article class="assignment-card"><h4>${e(w.kind)} · ${e(w.state)}</h4><pre>${e(w.details)}</pre><small>Expires ${e(date(w.expires))}</small>${w.state==='pending'?`<form data-aon-answer="${e(w.id)}" data-kind="${e(w.kind)}">${w.kind==='approval'?'<label>Decision<select name="answer"><option value="false">Decline</option><option value="true">Approve this task intent once</option></select></label>':'<label>Your answer<textarea name="answer" required maxlength="16000"></textarea></label>'}<button class="primary">Send answer</button></form>`:''}</article>`).join('')}
      <details open><summary>Send a message</summary><form data-aon-event><label>Task message<textarea name="message" required maxlength="16000"></textarea></label><button class="primary">Add to inbox</button></form></details>
      <details><summary>Progress and memory</summary>${[...details.memory,...(details.notes||[]).map(m=>({...m,key:'Shared note: '+m.key}))].map(m=>`<article class="assignment-card"><strong>${e(m.key)} · version ${m.version}</strong><pre>${e(m.body)}</pre><small>${e(m.author)} · ${e(m.author_state||'operator')} · ${e(date(m.updated))}</small></article>`).join('')||'<p>No saved memory yet.</p>'}
      <form data-aon-memory><label>Memory scope<select name="scope"><option value="task">Task progress and notes</option><option value="agent">Shared agent notes</option></select></label><label>Memory key<input name="key" value="progress" required maxlength="128"></label><label>Expected version<input name="version" type="number" min="0" value="${details.memory.find(m=>m.key==='progress')?.version||0}" required></label><label>Memory text<textarea name="body" maxlength="32000" required></textarea></label><button class="secondary">Save memory</button></form></details>
      <details><summary>Timers and schedules</summary><p>Times are entered in your device timezone (${e(Intl.DateTimeFormat().resolvedOptions().timeZone)}), stored as UTC. Repeats use elapsed seconds; missed occurrences are coalesced.</p>
      ${details.timers.map(t=>`<article class="assignment-card"><span>${e(date(t.due))} · ${t.every_seconds?`every ${t.every_seconds} seconds`:'once'} · ${e(t.state)}</span>${['active','paused'].includes(t.state)?`<div class="actions"><button class="secondary" data-timer="${e(t.id)}" data-state="${t.state==='active'?'paused':'active'}">${t.state==='active'?'Pause timer':'Resume timer'}</button><button class="secondary" data-timer="${e(t.id)}" data-state="canceled">Cancel timer</button></div>`:''}</article>`).join('')}
      <form data-aon-timer><label>Due time<input name="due" type="datetime-local" required></label><label>Repeat every seconds (0 for once)<input name="every_seconds" type="number" value="0" min="0" max="31622400" required></label><label>Message<input name="message" required maxlength="16000" value="Check task progress"></label><button class="primary">Schedule</button></form></details>
      <details><summary>Runs</summary>${details.runs.map(r=>`<article class="assignment-card"><div>${status(r.state)} · ${e(date(r.created))}</div><small>Worker: ${e(r.node_id||'Waiting for eligible worker')} · Session: ${e(r.session_id)}</small>${r.error?`<p class="error">${e(r.error)}</p>`:''}<button class="secondary" data-aon-job="${e(r.job_id)}">View execution</button></article>`).join('')}</details>
      <details><summary>Event inbox</summary>${details.events.slice(0,25).map(event=>`<article class="assignment-card"><strong>${e(event.source)} · ${e(event.state)}</strong><pre>${e(event.payload)}</pre></article>`).join('')}${pager('events',details.events.length>25,detailPages)}</details>
    </section>`;
  }
  // Automatic pickup is opt-in per project; nothing is picked up until a project is turned on.
  function pickup() {
    if(!data.pickup.length)return '';
    return `<article class="project-card" data-worker-pickup><h3>Automatic pickup</h3><p class="form-help">Workers take ready tickets only from projects turned on here, and only when a person approved the plan.</p>${data.pickup.map(p=>`<label><input type="checkbox" data-worker-project="${e(p.id)}" ${p.auto_pull?'checked':''}> Pick up ${e(p.name)} tickets</label>`).join('')}</article>`;
  }
  // Monti workers: dedicated workers that take ready Monti tickets on one machine.
  function workersSection() {
    const nodes=state.nodes||[];
    const limits=w=>`<label>Runs at once<input name="max_concurrent" type="number" min="1" max="64" value="${w?.max_concurrent??1}" required></label><label>Check Monti every (seconds)<input name="poll_seconds" type="number" min="15" max="3600" value="${w?.poll_seconds??60}" required></label><label>Runs per day<input name="max_runs_per_day" type="number" min="1" max="100" value="${w?.max_runs_per_day??5}" required></label>`;
    const rows=data.workers.map(w=>`<article class="project-card" data-worker-row="${e(w.id)}"><h3>${e(w.name)}</h3><p>${status(w.status)} · ${e(w.runner==='claude'?'Claude Code':'Codex')} on ${e(w.node_name||w.node_id)} · up to ${e(w.max_concurrent)} at once · ${e(w.runs_today)} of ${e(w.max_runs_per_day)} runs today · token …${e(w.token_hint)}</p>
      ${w.pause_reason?`<p class="error">${e(w.pause_reason)}</p>`:''}${w.last_note?`<p class="form-help">${e(w.last_note)}</p>`:''}
      <div class="actions"><button class="secondary" data-worker-pause="${e(w.id)}" data-paused="${w.paused}">${w.paused?'Resume worker':'Pause worker'}</button><button class="secondary" data-worker-delete="${e(w.id)}">Delete worker</button></div>
      <details><summary>Edit worker</summary><form data-aon-worker-edit="${e(w.id)}"><label>Worker instructions<textarea name="instructions" maxlength="20000">${e(w.instructions)}</textarea></label>${limits(w)}<label>Replace Monti token<input name="monti_token" type="password" autocomplete="off" placeholder="Leave blank to keep the current token"></label><button class="secondary">Save worker</button></form></details></article>`).join('');
    return `<div class="section-heading"><div><h2>Monti workers</h2><p>Each worker takes ready tickets from Monti on one machine and hands them back for review.</p></div></div>
      ${pickup()}
      ${rows||'<div class="empty"><h3>No Monti workers yet</h3><p>Register a worker in Monti, issue it a token, then add it here.</p></div>'}
      <details><summary>Add a Monti worker</summary><form data-aon-worker-create><label>Worker name<input name="name" required maxlength="80"></label><label>Machine<select name="node_id" required>${nodes.map(n=>`<option value="${e(n.id)}">${e(n.name)}</option>`).join('')}</select></label><label>Runner<select name="runner"><option value="claude">Claude Code</option><option value="codex">Codex</option></select></label><label>Monti worker token<input name="monti_token" type="password" autocomplete="off" required></label><label>Worker instructions<textarea name="instructions" maxlength="20000" placeholder="Optional guidance placed before every ticket"></textarea></label>${limits(null)}<p class="form-help">In Monti, register a worker for this machine with the resource tags it should take, then issue its actor a write token. Monti decides which tickets this worker is offered.</p><button class="primary">Add worker</button></form></details>`;
  }
  // Learned skills: proposals wait in Attention; approved skills are listed on Agents.
  const runnerName=r=>r==='claude'?'Claude Code':r==='codex'?'Codex':'An agent';
  function skillsReview() {
    const rows=data.skills.proposals.map(p=>{
      const change=p.base_version?`Changes version ${e(p.base_version)}`:'New skill';
      const stale=p.stale?`<p class="error">${p.current?`This skill is now at version ${e(p.current.version)}, so this edit is out of date. Reject it; a later run can refine the current version.`:'This skill was retired or replaced after the run proposed it. Reject it.'}</p>`:'';
      return `<article class="project-card" data-skill-proposal="${e(p.id)}"><h3>${e(p.name)}</h3><p>${change} · ${e(p.project||'Unknown project')}</p><p>${e(p.description)}</p>${p.reason?`<p class="form-help">Why: ${e(p.reason)}</p>`:''}<p class="form-help">From a ${e(runnerName(p.runner))} run on ${e(p.node_id)}: ${e((p.job_prompt||'').slice(0,120))}</p>${stale}
      ${p.current?`<details><summary>Current version ${e(p.current.version)}</summary><pre>${e(p.current.body)}</pre></details>`:''}
      <details><summary>Review and edit</summary><form data-aon-skill-decide="${e(p.id)}"><label>Description<input name="description" required maxlength="400" value="${e(p.description)}"></label><label>Skill text<textarea name="body" required maxlength="16384" rows="12">${e(p.body)}</textarea></label>${p.base_version?'':'<label><input type="checkbox" name="all_projects"> Use in all projects</label>'}<button class="primary" ${p.stale?'disabled':''}>Approve edited skill</button></form></details>
      <div class="actions"><button class="primary" data-skill-approve="${e(p.id)}" ${p.stale?'disabled':''}>Approve</button><button class="secondary" data-skill-reject="${e(p.id)}">Reject</button></div></article>`;}).join('');
    return rows?`<div class="section-heading"><div><h2>Skills to review</h2><p>Agents proposed these from their runs. Nothing changes until you approve.</p></div></div>${rows}`:'';
  }
  function skillsLibrary() {
    const rows=data.skills.skills.map(s=>`<article class="project-card" data-skill-row="${e(s.id)}"><h3>${e(s.name)}</h3><p>Version ${e(s.version)} · ${e(s.project||'All projects')} · used in ${e(s.uses)} ${s.uses===1?'run':'runs'}</p><p>${e(s.description)}</p>
      <details><summary>Skill text</summary><pre>${e(s.body)}</pre></details>
      <div class="actions"><button class="secondary" data-skill-export="${e(s.id)}">Copy to repo</button><button class="secondary" data-skill-retire="${e(s.id)}">Retire skill</button></div></article>`).join('');
    return `<div class="section-heading"><div><h2>Learned skills</h2><p>Approved procedures that every later run on the project gets, for Claude Code and Codex.</p></div></div>${rows||'<div class="empty"><h3>No learned skills yet</h3><p>Agents propose skills after successful runs. Review them in Attention.</p></div>'}`;
  }
  function render() {
    const surface=$('[data-agent-surface]');
    const drafts=surface?.dataset.agentContext===(activeAgent||'') && surface?.dataset.taskContext===(activeTask||'') ? [...surface.querySelectorAll('form[data-dirty="true"]')].filter(f=>!f.dataset.busy).map(f=>({attribute:[...f.attributes].find(a=>a.name.startsWith('data-aon-')),fields:[...f.elements].filter(x=>x.name).map(x=>({name:x.name,value:x.value,checked:x.checked}))})) : [];
    if(view==='attention') {
      $('#content').innerHTML=`<div data-agent-surface data-agent-context="${e(activeAgent||'')}" data-task-context="${e(activeTask||'')}">${skillsReview()}<div class="section-heading"><div><h2>Needs attention</h2><p>Outcomes and requests from your background agents.</p></div></div>${data.messages.slice(0,25).map(m=>`<article class="project-card"><strong>${e(m.kind)} · ${e(date(m.created))}</strong><pre>${e(m.body)}</pre><div class="actions"><button class="primary" data-open-task="${e(m.task_id)}">Open task</button><button class="secondary" data-ack="${e(m.id)}">Mark read</button></div></article>`).join('')||'<div class="empty"><h3>Nothing needs your attention</h3><p>Routine agent checks can finish quietly.</p></div>'}${pager('attention',data.messages.length>25,attentionPages)}</div>`;
    } else {
      const agent=data.agents.find(a=>a.id===activeAgent), policy=agent?parse(agent.policy):{};
      $('#content').innerHTML=`<div data-agent-surface data-agent-context="${e(activeAgent||'')}" data-task-context="${e(activeTask||'')}"><div class="section-heading"><div><h2>Standing agents</h2><p>Agents wake for events, do bounded work, then sleep.</p></div></div>
        <div class="agent-list">${data.agents.map(a=>`<button class="secondary ${a.id===activeAgent?'active':''}" data-agent="${e(a.id)}">${e(a.name)} · ${a.paused?'Paused':e(a.runner)}</button>`).join('')||'<div class="empty"><h3>No agents yet</h3><p>Add a project, then create a standing agent.</p></div>'}</div>${pager('agents',data.has_more,pages)}
        ${agent?`<section class="project-card"><h3>${e(agent.name)}</h3><p>${agent.paused?'Paused; queued runs will wait.':'Active'} · ${e(agent.runner)} · ${policy.max_runs_per_day} runs/day · ${policy.run_timeout_seconds}s deadline</p><button class="secondary" data-aon="pause">${agent.paused?'Resume agent':'Pause agent'}</button>
        <details><summary>Instructions and coordination policy</summary><p>Node and runner permissions remain the execution boundary. Exact pending tool-call suspension and provider cost caps are unavailable.</p><form data-aon-policy><label>Standing instructions<textarea name="instructions" required maxlength="16000">${e(agent.instructions)}</textarea></label>${['max_runs_per_day','max_concurrent','min_wake_seconds','run_timeout_seconds','quiet_start_utc','quiet_end_utc','digest_seconds'].map(k=>`<label>${e(k.replaceAll('_',' '))}<input name="${k}" type="number" value="${policy[k]}" required></label>`).join('')}${['allow_memory','allow_timers','allow_messages'].map(k=>`<label><input type="checkbox" name="${k}" ${policy[k]?'checked':''}> ${e(k.replaceAll('_',' '))}</label>`).join('')}<button class="secondary">Save instructions and policy</button></form></details>
        <details ${sourceSecret?'open':''}><summary>Event sources</summary><p>Source credentials can append events to this agent's tasks. Copy a newly created credential once and keep it private.</p>${sources.map(s=>`<div class="actions"><span>${e(s.name)} · ${s.revoked?'Revoked':'Active'}</span>${s.revoked?'':`<button class="secondary" data-source-revoke="${e(s.id)}">Revoke source</button>`}</div>`).join('')}<form data-aon-source><label>Source name<input name="name" required maxlength="128"></label><button class="secondary">Create source credential</button></form><div data-source-secret>${sourceSecret?`<label>Copy credential now<textarea readonly autocomplete="off" aria-label="Copy credential now">${e(sourceSecret)}</textarea></label>`:''}</div></details>
        <form data-aon-task><label>Task objective<textarea name="objective" required maxlength="16000" placeholder="Watch CI for this change and report when it needs attention"></textarea></label><button class="primary">Start task</button></form></section>
        <div class="agent-list">${data.tasks.slice(0,25).map(t=>`<button class="secondary" data-task="${e(t.id)}">${e(t.objective.slice(0,90))} · ${e(t.state)}</button>`).join('')}</div>${pager('tasks',data.tasks.length>25,taskPages)}${taskDetail()}`:''}${workersSection()}${skillsLibrary()}</div>`;
    }
    bind();
    for(const draft of drafts){
      const form=[...document.querySelectorAll('[data-agent-surface] form')].find(f=>f.getAttribute(draft.attribute.name)===draft.attribute.value);
      if(!form)continue;for(const field of draft.fields){const input=form.elements.namedItem(field.name);if(input){input.value=field.value;if(input.type==='checkbox')input.checked=field.checked;}}
      form.dataset.dirty='true';for(let parent=form.parentElement;parent;parent=parent.parentElement)if(parent.tagName==='DETAILS')parent.open=true;
    }
  }
  async function update(route,body) {await api('agents/'+route,body);await refresh(view);}
  function bind() {
    const surface=$('[data-agent-surface]');
    const displayedTask=surface?.dataset.taskContext||null;
    const displayedAgent=surface?.dataset.agentContext||null;
    const displayedAgentRecord=data.agents.find(agent=>agent.id===displayedAgent);
    document.querySelectorAll('[data-agent-surface] form').forEach(form=>{form.addEventListener('input',()=>{form.dataset.dirty='true';});form.addEventListener('pointerdown',()=>{holdUntil=Date.now()+300;setTimeout(()=>{if(deferredRender)renderWhenNotEditing();},350);});});
    const bindAll=(selector,fn)=>document.querySelectorAll(selector).forEach(el=>el.onclick=()=>Promise.resolve(fn(el)).catch(showError));
    bindAll('[data-agent]',async el=>{generation++;activeAgent=el.dataset.agent;sourceSecret=null;activeTask=null;details=null;taskBefore=null;taskPages=[];await refresh(view);});
    bindAll('[data-task]',async el=>{generation++;activeTask=el.dataset.task;detailBefore=null;detailPages=[];await refresh(view);});
    bindAll('[data-aon-job]',el=>{view='queue';resetWorkspacePage();selected=el.dataset.aonJob;return window.refresh();});
    bindAll('[data-aon]',async el=>{
      if(el.dataset.aon==='pause'){await update('pause',{id:displayedAgent,paused:!displayedAgentRecord.paused});}
      if(el.dataset.aon==='cancel'&&window.confirm('Cancel this task and its timers? Running execution will receive a cancellation request.'))await update('cancel-task',{id:displayedTask});
      if(el.dataset.aon==='fresh'&&window.confirm('Start a fresh provider session and worktree using portable memory? This does not restore the old transcript or uncommitted files.'))await update('new-session',{id:displayedTask});
    });
    bindAll('[data-ack]',el=>update('ack',{id:el.dataset.ack}));
    const worker=async(id,action,body={})=>{await api(`worker-agents/${encodeURIComponent(id)}${action?'/'+action:''}`,body);await refresh(view);};
    document.querySelectorAll('[data-worker-project]').forEach(el=>el.onchange=async()=>{el.disabled=true;try{await api('worker-agents/projects',{project_id:el.dataset.workerProject,auto_pull:el.checked});await refresh(view);}catch(error){el.checked=!el.checked;showError(error);}finally{el.disabled=false;}});
    bindAll('[data-worker-pause]',el=>worker(el.dataset.workerPause,el.dataset.paused==='true'?'resume':'pause'));
    bindAll('[data-worker-delete]',el=>{if(window.confirm('Delete this Monti worker? Its Monti worker and token are not changed.'))return worker(el.dataset.workerDelete,'delete');});
    const skill=async(route,body)=>{await api('skills/'+route,body);await refresh(view);};
    bindAll('[data-skill-approve]',el=>skill('decide',{id:el.dataset.skillApprove,decision:'approve'}));
    bindAll('[data-skill-reject]',el=>skill('decide',{id:el.dataset.skillReject,decision:'reject'}));
    bindAll('[data-skill-retire]',el=>{if(window.confirm('Retire this skill? Later runs stop getting it; its history is kept.'))return skill('retire',{id:el.dataset.skillRetire});});
    bindAll('[data-skill-export]',async el=>{
      // Why: copying into the repository is ordinary work, so it goes through New work and its pull request.
      const exported=await api('skills/export',{id:el.dataset.skillExport});const form=$('#jobform');
      form.reset();form.elements.project_id.innerHTML=state.projects.map(p=>`<option value="${e(p.id)}">${e(p.name)} / ${e(p.repository)}</option>`).join('');if(exported.project_id)form.elements.project_id.value=exported.project_id;form.elements.prompt.value=exported.prompt;form.elements.project_id.dispatchEvent(new Event('change'));$('#compose').showModal();
    });
    bindAll('[data-timer]',el=>update('timer-state',{id:el.dataset.timer,state:el.dataset.state}));
    bindAll('[data-source-revoke]',el=>update('revoke-source',{id:el.dataset.sourceRevoke}));
    bindAll('[data-open-task]',async el=>{
      // Resolve ownership through the bounded agent/task API, including tasks outside the current page.
      const owner=await api('agents/locate',{task_id:el.dataset.openTask});
      generation++;activeAgent=owner.agent_id;sourceSecret=null;activeTask=el.dataset.openTask;before=null;taskBefore=null;view='agents';
      await refresh(view);window.render();
    });
    bindAll('[data-aon-page]',async el=>{
      const [type,direction]=el.dataset.aonPage.split(':');
      let cursor,history,rows,next;
      if(type==='agents'){cursor=before;history=pages;rows=data.agents;next=data.next_before;}
      if(type==='tasks'){cursor=taskBefore;history=taskPages;rows=data.tasks;next=rows[24]?.seq;}
      if(type==='events'){cursor=detailBefore;history=detailPages;rows=details.events;next=rows[24]?.seq;}
      if(type==='attention'){cursor=attentionBefore;history=attentionPages;rows=data.messages;next=rows[24]?.seq;}
      if(direction==='older'){history.push(cursor);cursor=next;}else if(direction==='newer'){cursor=history.pop();}else{history.length=0;cursor=null;}
      if(type==='agents'){before=cursor;activeAgent=null;sourceSecret=null;activeTask=null;details=null;taskBefore=null;taskPages=[];detailBefore=null;detailPages=[];}if(type==='tasks')taskBefore=cursor;if(type==='events')detailBefore=cursor;if(type==='attention')attentionBefore=cursor;
      await refresh(view);
    });
    const form=(selector,fn)=>{const el=$(selector);if(el)el.onsubmit=async event=>{event.preventDefault();if(el.dataset.busy)return;el.dataset.busy='true';mutations++;const values=Object.fromEntries(new FormData(el));try{await fn(values,el);delete el.dataset.dirty;if(el.contains(document.activeElement))document.activeElement.blur();await refresh(view);}catch(error){showError(error);}finally{delete el.dataset.busy;mutations--;setTimeout(()=>{if(deferredRender)renderWhenNotEditing();},350);}};};
    const numbers=v=>({...v,max_concurrent:Number(v.max_concurrent),poll_seconds:Number(v.poll_seconds),max_runs_per_day:Number(v.max_runs_per_day)});
    form('[data-aon-worker-create]',async(v,el)=>{await api('worker-agents',numbers(v));el.reset();});
    document.querySelectorAll('[data-aon-worker-edit]').forEach(el=>form(`[data-aon-worker-edit="${CSS.escape(el.dataset.aonWorkerEdit)}"]`,v=>{const body=numbers(v);if(!body.monti_token)delete body.monti_token;return api(`worker-agents/${encodeURIComponent(el.dataset.aonWorkerEdit)}`,body);}));
    document.querySelectorAll('[data-aon-skill-decide]').forEach(el=>form(`[data-aon-skill-decide="${CSS.escape(el.dataset.aonSkillDecide)}"]`,v=>api('skills/decide',{id:el.dataset.aonSkillDecide,decision:'approve',description:v.description,body:v.body,all_projects:v.all_projects==='on'})));
    form('[data-aon-task]',async(v,el)=>{const created=await api('agents/task',{agent_id:displayedAgent,objective:v.objective,request_id:el.dataset.requestId||=(crypto.randomUUID())});if(activeAgent===displayedAgent)activeTask=created.id;el.reset();delete el.dataset.requestId;});
    form('[data-aon-event]',async(v,el)=>{await api('agents/event',{task_id:displayedTask,source_id:el.dataset.requestId||=(crypto.randomUUID()),payload:{message:v.message}});el.reset();delete el.dataset.requestId;});
    form('[data-aon-memory]',v=>api('agents/memory',{...v,task_id:displayedTask,version:Number(v.version)}));
    form('[data-aon-timer]',v=>api('agents/timer',{task_id:displayedTask,due:Math.floor(new Date(v.due).getTime()/1000),every_seconds:Number(v.every_seconds),payload:{message:v.message}}));
    form('[data-aon-policy]',(v,el)=>{const agent=displayedAgentRecord,policy=parse(agent.policy);for(const key of Object.keys(policy))policy[key]=key.startsWith('allow_')?el.elements[key].checked:Number(v[key]);return api('agents/update',{id:displayedAgent,version:agent.version,instructions:v.instructions,policy});});
    form('[data-aon-source]',async(v,el)=>{const source=await api('agents/source',{agent_id:displayedAgent,name:v.name});if(activeAgent!==displayedAgent)return;sourceSecret=source.token;const target=$('[data-source-secret]');target.innerHTML='<label>Copy credential now<textarea readonly autocomplete="off" aria-label="Copy credential now"></textarea></label>';target.querySelector('textarea').value=source.token;el.reset();});
    document.querySelectorAll('[data-aon-answer]').forEach(el=>el.onsubmit=async event=>{event.preventDefault();try{const answer=new FormData(el).get('answer');await api('agents/answer',{id:el.dataset.aonAnswer,answer:el.dataset.kind==='approval'?answer==='true':answer});if(el.contains(document.activeElement))document.activeElement.blur();await refresh(view);}catch(error){showError(error);}});
  }
  function create() {
    let dialog=$('#agent-dialog');
    if(!dialog){dialog=document.createElement('dialog');dialog.id='agent-dialog';document.body.appendChild(dialog);}
    dialog.innerHTML=`<form><div class="dialog-head"><h2>Create standing agent</h2><button type="button" class="close" aria-label="Close">×</button></div><label>Name<input name="name" required maxlength="128"></label><label>Project<select name="project_id" required>${state.projects.map(p=>`<option value="${e(p.id)}">${e(p.name)} / ${e(p.repository)}</option>`).join('')}</select></label><label>Runner<select name="runner"><option value="codex">Codex</option><option value="claude">Claude Code</option></select></label><label>Standing instructions<textarea name="instructions" required maxlength="16000" rows="5"></textarea></label><p>Defaults: 24 runs per UTC day, one run at a time, a 60-second minimum wake interval, and a 30-minute run deadline. Use Native or Hybrid environments for task tools.</p><p class="dialog-error error" role="alert"></p><button class="primary">Create agent</button></form>`;
    dialog.querySelector('.close').onclick=()=>dialog.close();dialog.querySelector('form').onsubmit=async event=>{event.preventDefault();try{const created=await api('agents/create',Object.fromEntries(new FormData(event.target)));activeAgent=created.id;sourceSecret=null;activeTask=null;view='agents';dialog.close();await refresh(view);window.render();}catch(error){dialog.querySelector('.dialog-error').textContent=error.message;}};
    dialog.showModal();
  }
  return {handles,refresh,render,reset,create,editing:()=>mutations>0||Date.now()<holdUntil};
})();
