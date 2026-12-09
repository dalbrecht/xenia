const $ = selector => document.querySelector(selector);
const escapeHtml = value => String(value ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
let state = { projects: [], nodes: [], jobs: [], now: 0 };
let view = 'conversations', selected = null, projectFilter = '', nodeFilter = '';
let token = localStorage.getItem('xenia-device-token') || sessionStorage.getItem('xenia-token') || '';
function takePairingCode() {
  const code = new URLSearchParams(location.hash.slice(1)).get('pair');
  if (code) history.replaceState(null, '', location.pathname + location.search);
  return code;
}
const pairingCode = takePairingCode();
let authGeneration = 0;
let workspaceCursor = null, workspaceHistory = [], workspaceGeneration = 0, workspaceRequest = 0;
let turnPage = null, turnCursor = null, turnHistory = [], detailGeneration = 0, turnRequest = 0, outputRequest = 0;
function clearSelection() {
  selected = null; turnPage = null; turnCursor = null; turnHistory = []; detailGeneration++;
  outputCache = {}; approvalCache = {}; approvalGeneration++; followTarget = null; followDraft = '';
}
function resetWorkspacePage() { workspaceCursor = null; workspaceHistory = []; workspaceGeneration++; clearSelection(); }
function pageControls(kind, page, history) {
  return `<div class="actions history-pages"><button class="secondary" data-${kind}-page="older" ${page?.has_more ? '' : 'disabled'}>Earlier ${kind === 'turn' ? 'turns' : 'work'}</button>${history.length ? `<button class="secondary" data-${kind}-page="newer">Newer ${kind === 'turn' ? 'turns' : 'work'}</button><button class="secondary" data-${kind}-page="latest">Latest ${kind === 'turn' ? 'turns' : 'work'}</button>` : ''}</div>`;
}

let outputCache = {};
let approvalCache = {};
let approvalGeneration = 0;
let followTarget = null, followDraft = '';
let questionDrafts = {};
let deferredRender = false;
function renderWhenNotEditing() {
  if (AgentUI.editing() || document.activeElement?.closest('[data-follow-form], [data-question-form], [data-agent-surface] form, [data-worker-code-form], [data-terminal-panel]')) { deferredRender = true; return; }
  deferredRender = false; render();
}
document.addEventListener('focusout', () => setTimeout(() => { if (deferredRender) renderWhenNotEditing(); }, 0));

async function api(path, body) {
  const generation = authGeneration;
  const response = await fetch('/api/' + path, {
    method: body ? 'POST' : 'GET',
    headers: { Authorization: 'Bearer ' + token, ...(body ? { 'Content-Type': 'application/json' } : {}) },
    body: body ? JSON.stringify(body) : undefined
  }).catch(error => { if (generation !== authGeneration) throw Error('Session ended.'); throw error; });
  if (generation !== authGeneration) throw Error('Session ended.');
  if (response.status === 401) {
    localStorage.removeItem('xenia-device-token');
    if (!tailscaleTried) signInWithTailscale();
    else if (!$('#auth').open) $('#auth').showModal();
    throw Error('Enter a valid controller token.');
  }
  if (!response.ok) {
    let error;
    try { error = (await response.json()).error; } catch {}
    throw Error(error || 'Request failed');
  }
  const result = await response.json();
  if (generation !== authGeneration) throw Error('Session ended.');
  return result;
}

const stateIcons = {
  clock:'<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  spinner:'<circle cx="12" cy="12" r="9" opacity=".22"/><path d="M12 3a9 9 0 0 1 9 9"/>',
  check:'<circle cx="12" cy="12" r="9"/><path d="m8 12 3 3 5-6"/>',
  error:'<circle cx="12" cy="12" r="9"/><path d="m9 9 6 6m0-6-6 6"/>',
  cancel:'<circle cx="12" cy="12" r="9"/><path d="m6 6 12 12"/>',
  stop:'<circle cx="12" cy="12" r="9"/><rect x="9" y="9" width="6" height="6" rx="1"/>',
  pause:'<circle cx="12" cy="12" r="9"/><path d="M9 8v8m6-8v8"/>',
  warning:'<path d="m12 3 10 18H2L12 3Zm0 6v5m0 3h.01"/>',
  question:'<circle cx="12" cy="12" r="9"/><path d="M9 9a3 3 0 0 1 6 0c0 2-3 2-3 5m0 3h.01"/>',
  folder:'<path d="M3 7V5a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z"/>',
  cleaned:'<path d="M3 7V5a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z"/><path d="m8 13 3 3 5-6"/>'
};
function stateIcon(name) {
  return `<svg class="state-icon ${name === 'spinner' ? 'is-spinning' : ''}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">${stateIcons[name] || stateIcons.question}</svg>`;
}
const jobStateAppearance = {
  queued:['clock','amber'],running:['spinner','blue'],succeeded:['check','green'],failed:['error','red'],
  canceled:['cancel','slate'],cancel_requested:['stop','amber'],interrupted:['warning','amber'],
  unknown:['question','amber'],awaiting_approval:['pause','purple'],needs_review:['warning','amber'],
  idle:['clock','slate'],working:['spinner','blue'],paused:['pause','slate'],sleeping:['pause','slate'],waiting:['pause','purple'],budget_exhausted:['warning','amber'],blocked:['stop','amber'],completed:['check','green'],
  online:['check','green'],offline:['cancel','slate'],never_connected:['clock','amber'],revoked:['stop','red'],ready:['check','green'],preparing:['spinner','blue'],needs_setup:['warning','amber'],removed:['cancel','slate']
};
function status(value) {
  const [icon,tone] = jobStateAppearance[value] || ['question','slate'];
  return `<span class="status ${escapeHtml(value)} tone-${tone}">${stateIcon(icon)}${escapeHtml(value.replaceAll('_', ' '))}</span>`;
}

const shorten = value => escapeHtml(value.length > 90 ? value.slice(0, 90) + '…' : value);
function groups() { return state.jobs.map(job => ({id:job.conversation_id, jobs:[job]})); }
function actions(job) {
  const terminal = ['succeeded', 'failed', 'canceled', 'interrupted'].includes(job.state);
  const cleanupBlocked = ['queued', 'running', 'unknown', 'succeeded'].includes(job.cleanup_state);
  return `<div class="actions job-actions">
    ${job.cleanup_state === 'unknown' ? `<button data-cleanup-resolve="${escapeHtml(job.id)}" class="secondary">Resolve cleanup</button>` : ''}
    ${job.state === 'unknown' ? `<button data-resolve="${escapeHtml(job.id)}" class="secondary">Resolve interrupted work</button>` : ''}
    ${['queued', 'running'].includes(job.state) ? `<button data-cancel="${escapeHtml(job.id)}" class="secondary">Cancel work</button>` : ''}
    ${job.worktree && terminal && !cleanupBlocked ? `<button data-cleanup="${escapeHtml(job.id)}" class="secondary">Remove worktree</button>` : ''}
    ${job.session_id && terminal && !cleanupBlocked && !job.has_followup ? `<button data-follow="${escapeHtml(job.id)}" class="primary">Follow up</button>` : ''}
  </div>`;
}
function queueReason(job) {
  if (job.state !== 'queued') return '';
  const candidates = job.node_id ? state.nodes.filter(n => n.id === job.node_id) : state.nodes;
  if (!candidates.some(n => state.now - n.last_seen < 15)) return 'Waiting for an assigned or eligible node to connect.';
  const eligible = candidates.filter(n => state.now - n.last_seen < 15 && JSON.parse(n.runners).includes(job.runner) && JSON.parse(n.eligible).includes(job.project_id));
  if (!eligible.length) return 'Waiting for a connected node with the runner and repository.';
  return 'Waiting for available node capacity.';
}
function details(jobs, last) {
  return `<div class="detail"><div class="detail-meta"><span>Node: ${escapeHtml(state.nodes.find(n => n.id === last.node_id)?.name || 'Automatic')}</span><span>Branch: ${escapeHtml(last.branch || 'Pending')}</span></div>
  ${last.worktree ? `<p class="path">${escapeHtml(last.worktree)}</p>` : ''}
  ${queueReason(last) ? `<p class="path">${escapeHtml(queueReason(last))}</p>` : ''}
  ${last.cleanup_state ? `<p class="path">Cleanup: ${escapeHtml(last.cleanup_state)}${last.cleanup_state === 'succeeded' ? ' · Worktree removed; branch retained.' : ''} ${escapeHtml(last.cleanup_error || '')}</p>` : ''}
  ${view === 'conversations' ? pageControls('turn', turnPage, turnHistory) : ''}
  ${turnHistory.length ? '<p class="path">Viewing earlier turns. Actions below apply to the latest turn.</p>' : ''}
  ${!turnPage ? '<p class="path">Loading conversation…</p>' : ''}
  ${jobs.map(job => { const output = outputCache[job.id]; return `<div class="message"><strong>You</strong><p>${escapeHtml(job.prompt)}</p><strong>${escapeHtml(job.runner)}</strong>${job.error ? `<p class="error">${escapeHtml(job.error)}</p>` : ''}${output?.history?.length ? '<p class="path">Viewing earlier output; live updates are shown on the latest page.</p>' : ''}<pre>${escapeHtml(formatRunnerEvents(output?.text || '') || 'Waiting for agent output…')}</pre>${output?.has_more || output?.history?.length ? `<div class="actions"><button class="secondary" data-output-older="${escapeHtml(job.id)}" ${output.has_more ? '' : 'disabled'}>Earlier output</button>${output.history?.length ? `<button class="secondary" data-output-newer="${escapeHtml(job.id)}">Newer output</button><button class="secondary" data-output-latest="${escapeHtml(job.id)}">Latest output</button>` : ''}</div>` : ''}${(approvalCache[job.id] || []).map(approvalCard).join('')}</div>`; }).join('')}
  ${actions(last)}
  ${followTarget === last.id ? `<form data-follow-form="${escapeHtml(last.id)}" class="follow-form"><label>Follow-up message<textarea name="prompt" rows="4" required placeholder="Continue the conversation…">${escapeHtml(followDraft)}</textarea></label><div class="actions"><button type="button" data-close-follow class="secondary">Cancel</button><button class="primary">Send follow-up</button></div></form>` : ''}</div>`;
}
function questionCard(request) {
  const questions = request.details?.questions;
  if (!Array.isArray(questions) || !questions.length || questions.length > 16 || questions.some(q => typeof q.question !== 'string' || !q.question.trim()) || new Set(questions.map(q => q.question)).size !== questions.length) {
    return `<section class="approval" aria-label="Agent question"><strong>Agent question</strong><p class="error">This question cannot be displayed safely.</p><div class="actions"><button class="secondary" data-approval-id="${escapeHtml(request.id)}" data-approval-decision="decline">Deny</button></div></section>`;
  }
  if (request.decision) return `<section class="approval" aria-label="Agent question"><strong>Agent question</strong><p class="approval-result">${request.decision === 'answer' ? 'Answered' : 'Denied'}; waiting for the worker to acknowledge delivery.</p></section>`;
  return `<section class="approval" aria-label="Agent question"><strong>Agent question</strong><form data-question-form="${escapeHtml(request.id)}">${questions.map((q, index) => `<label>${escapeHtml(q.question)}${Array.isArray(q.options) && q.options.length ? `<span class="question-options">${q.options.map(o => `${escapeHtml(o.label || '')}${o.description ? ` — ${escapeHtml(o.description)}` : ''}`).join('<br>')}</span>` : ''}<textarea data-question-index="${index}" rows="2" required placeholder="${q.multiSelect ? 'Enter choices or your own answer' : 'Enter a choice or your own answer'}">${escapeHtml(questionDrafts[request.id]?.[index] || '')}</textarea></label>`).join('')}<div class="actions"><button type="button" class="secondary" data-approval-id="${escapeHtml(request.id)}" data-approval-decision="decline">Deny</button><button class="primary">Send answers</button></div></form></section>`;
}
function approvalCard(request) {
  if (request.kind === 'question') return questionCard(request);
  const label = request.kind === 'command' ? 'Command approval' : request.kind === 'question' ? 'Agent question' : request.kind === 'tool' ? 'Tool approval' : 'File change approval';
  const details = JSON.stringify(request.details, null, 2).replace(/[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g, char => `\\u${char.charCodeAt(0).toString(16).padStart(4, '0')}`);
  return `<section class="approval" aria-label="${label}"><strong>${label}</strong><p>Review the complete request before deciding. This decision applies once.</p>${request.kind === 'tool' ? '<p>Claude Code does not provide the shell’s current directory in this request. It may differ from the worktree shown above.</p>' : ''}<pre>${escapeHtml(details)}</pre>${request.decision ? `<p class="approval-result">${request.decision === 'accept' ? 'Approved' : request.decision === 'answer' ? 'Answered' : 'Denied'}; waiting for the worker to acknowledge delivery.</p>` : `${request.can_accept ? '' : '<p class="error">The request lacks complete or supported details. It can only be denied.</p>'}<div class="actions"><button class="secondary" data-approval-id="${escapeHtml(request.id)}" data-approval-decision="decline">Deny</button><button class="primary" data-approval-id="${escapeHtml(request.id)}" data-approval-decision="accept" ${request.can_accept ? '' : 'disabled'}>Allow once</button></div>`}</section>`;
}
function worktreeStatus(job) {
  const appearances = {
    succeeded:['Worktree removed','cleaned','green'],queued:['Cleanup queued','clock','amber'],
    running:['Removing worktree','spinner','blue'],failed:['Cleanup failed','warning','red'],
    unknown:['Cleanup uncertain','question','amber']
  };
  const appearance = appearances[job.cleanup_state] || (job.worktree ? ['Worktree retained','folder','indigo'] : null);
  if(!appearance)return '';
  const [label,icon,tone] = appearance;
  return `<span class="worktree-state ${escapeHtml(job.cleanup_state || 'retained')} tone-${tone}">${stateIcon(icon)}${escapeHtml(label)}</span>`;
}

function workRow(id, jobs) {
  const first = jobs[0], last = jobs[jobs.length - 1];
  return `<button class="work-row ${selected === id ? 'active' : ''}" data-job="${escapeHtml(id)}"><span class="job-icon">${last.runner === 'codex' ? 'C' : '✳'}</span><span class="job-main"><strong>${shorten(view === 'conversations' ? last.conversation_prompt : first.prompt)}</strong><small>${escapeHtml(last.project)} / ${escapeHtml(last.repository)} · ${escapeHtml(last.runner)}${last.pinned ? ' · Kept open' : ''}${view === 'conversations' && last.turn_count > 1 ? ` · ${last.turn_count} turns` : ''}</small></span><span class="job-states">${status(last.approval_pending ? 'awaiting_approval' : last.state === 'succeeded' && last.permission_denied ? 'needs_review' : last.state)}${worktreeStatus(last)}</span><span class="arrow">›</span></button>${selected === id ? details(turnPage?.jobs || [], last) : ''}`;
}
function filters() {
  return `<div class="filters"><label>Project <select id="project-filter" aria-label="Project filter"><option value="">All projects</option>${state.projects.map(p => `<option value="${escapeHtml(p.id)}" ${projectFilter === p.id ? 'selected' : ''}>${escapeHtml(p.name)} / ${escapeHtml(p.repository)}</option>`).join('')}</select></label><label>Node <select id="node-filter" aria-label="Node filter"><option value="">All nodes</option>${state.nodes.map(n => `<option value="${escapeHtml(n.id)}" ${nodeFilter === n.id ? 'selected' : ''}>${escapeHtml(n.name)}</option>`).join('')}</select></label></div>`;
}
function enrollmentRequests() {
  const requests = state.enrollments || [];
  const command = `xenia pair ${location.origin}`;
  const card = r => `<article class="enrollment-card" data-enrollment-request="${escapeHtml(r.id)}"><div><strong>${escapeHtml(r.name)}</strong><small>${escapeHtml(r.node_id)} · ${escapeHtml(r.platform)}${r.created ? ` · requested ${escapeHtml(new Date(r.created * 1000).toLocaleTimeString())}` : ''}</small>${r.state === 'approved' ? '' : `<small>Code <code class="enrollment-code">${escapeHtml(r.code)}</code> · expires ${escapeHtml(new Date(r.expires * 1000).toLocaleTimeString())}</small>`}</div>${r.state === 'approved' ? '<span class="status running">Approved · waiting for worker</span>' : `<div class="enrollment-actions"><button class="primary" data-enrollment="${escapeHtml(r.id)}" data-decision="approved" aria-label="Approve ${escapeHtml(r.name)}">Approve</button><button class="secondary" data-enrollment="${escapeHtml(r.id)}" data-decision="rejected" aria-label="Reject ${escapeHtml(r.name)}">Reject</button></div>`}</article>`;
  return `<section class="enrollment-requests"><h2>Connect a worker</h2><p>On the worker, run <code>${escapeHtml(command)}</code>, or choose Request access in the desktop app. It appears here within a few seconds; select Approve. Requests expire after five minutes.</p>`
    + (requests.length ? `<h3>Waiting for approval</h3><p class="form-help">Names and platforms are reported by the worker. Approve only machines you are pairing; the code matches the one the worker shows.</p>${requests.map(card).join('')}` : '')
    + `<label>Controller address<input aria-label="Worker controller address" readonly value="${escapeHtml(location.origin)}"></label></section>`;
}
function nodePolicy(node) { try { return typeof node.policy === 'string' ? JSON.parse(node.policy) : node.policy || {}; } catch { return {}; } }
function policySummary(node) {
  const p = nodePolicy(node);
  if (!p.platform) return '<small>Update this worker to configure local project permissions.</small>';
  return `<details class="node-policy"><summary>Local permissions · ${escapeHtml(p.platform)} · maximum ${escapeHtml(p.max_workers)} workers</summary><p>${escapeHtml((p.runners || []).join(', ') || 'No runners allowed')}<br>Checkouts: ${p.project_checkout ? 'allowed' : 'blocked'} · Scripts: ${p.setup_scripts ? 'allowed' : 'blocked'} · Docker: ${p.containers ? 'allowed' : 'blocked'}<br>Projects: ${escapeHtml(p.projects?.length ? p.projects.join(', ') : 'All project directories')}</p><small>Change these settings in the desktop app on this node.</small></details>`;
}
function assignmentCard(a) {
  const node = state.nodes.find(n => n.id === a.node_id);
  return `<article class="assignment-card" data-assignment="${escapeHtml(a.id)}"><div><strong>${escapeHtml(node?.name || a.node_id)}</strong>${status(a.state)}<small>${escapeHtml(a.step || (a.state === 'queued' ? 'Waiting for worker and available capacity' : ''))}</small>${a.worktree ? `<small class="path">Setup worktree: ${escapeHtml(a.worktree)}</small>` : ''}${a.revision ? `<small>Revision ${escapeHtml(a.revision.slice(0,12))}</small>` : ''}</div>${a.error ? `<p class="error">${escapeHtml(a.error)}</p>` : ''}${a.log ? `<details><summary>Latest setup output</summary><pre>${escapeHtml(a.log)}</pre></details>` : ''}<div class="assignment-actions">${['failed','unknown','needs_setup'].includes(a.state) ? `<button class="secondary" data-prepare="${escapeHtml(a.id)}">Retry setup</button>` : ''}${!['preparing','unknown','removed'].includes(a.state) ? `<button class="secondary" data-unassign="${escapeHtml(a.id)}">Unassign</button>` : ''}</div></article>`;
}
function projectCard(p) {
  const assignments=(state.assignments || []).filter(a => a.project_id === p.id && a.state !== 'removed');
  return `<article class="project-card"><div class="project-heading"><div><h3><span>${escapeHtml(p.name)}</span> / <span>${escapeHtml(p.repository)}</span></h3><small>${escapeHtml(p.environment?.mode || 'Manual checkout')} ${p.environment ? `· ${escapeHtml(p.environment.ref)}` : ''}</small></div><div class="assignment-actions"><button class="secondary" data-environment="${escapeHtml(p.id)}">Environment</button><button class="primary" data-assign="${escapeHtml(p.id)}" ${p.environment ? '' : 'disabled title="Configure the project environment first"'}>Assign node</button></div></div>${assignments.map(assignmentCard).join('')}</article>`;
}
function render() {
  $('#title').textContent = { conversations:'Conversations', queue:'Work queue', nodes:'Nodes', projects:'Projects', agents:'Agents', attention:'Needs attention' }[view];
  document.querySelectorAll('nav button').forEach(button => (button.classList.toggle('selected', button.dataset.view === view),button.setAttribute('aria-current',button.dataset.view === view ? 'page' : 'false')));
  const newLabel = AgentUI.handles(view) ? 'Create agent' : view === 'projects' ? 'Add project' : view === 'nodes' ? 'Connect worker' : 'New work';
  $('#new .toolbar-label').textContent = newLabel; $('#new').setAttribute('aria-label',newLabel); $('#new').title = newLabel;
  if (AgentUI.handles(view)) { AgentUI.render(); return; }
  let html = '';
  if (view === 'conversations' || view === 'queue') {
    const rows = view === 'queue' ? state.jobs.map(job => ({ id: job.id, jobs: [job] })) : groups();
    const visible = rows.filter(row => (!projectFilter || row.jobs.some(j => j.project_id === projectFilter)) && (!nodeFilter || row.jobs.some(j => j.node_id === nodeFilter)));
    html = `<div class="section-heading"><div><h2>${view === 'queue' ? 'All work' : 'Recent conversations'}</h2><p>${view === 'queue' ? 'Track work across your projects and nodes.' : 'Your agent work, in one place.'}</p></div><span class="count">${state.total ?? visible.length} total</span></div>${filters()}`;
    if (!visible.length) html += `<div class="empty"><div class="empty-icon">✳</div><h3>${projectFilter || nodeFilter ? 'No matching work' : 'No work yet'}</h3><p>${projectFilter || nodeFilter ? 'Try a different filter.' : 'Add a project, then start a conversation with an agent.'}</p>${projectFilter || nodeFilter ? '' : '<button class="secondary" id="empty-action">Add a project</button>'}</div>`;
    else html += `<div class="work-list">${visible.map(row => workRow(row.id, row.jobs)).join('')}</div>`;
    html += pageControls('work', state, workspaceHistory);
  } else if (view === 'nodes' && NodeUI.isOpen()) {
    html = NodeUI.html(state.nodes.find(n => n.id === NodeUI.id()), state.now);
  } else if (view === 'nodes') {
    html = `<div class="section-heading"><div><h2>Worker nodes</h2><p>Machines available to run your agents.</p></div><span class="count">${state.nodes.length} total</span></div>` + (state.nodes.length ? `<div class="work-list">${state.nodes.map(n => `<div class="work-row node-row"><span class="job-icon node-icon">▣</span><span class="job-main"><button class="link-button node-open" data-node-open="${escapeHtml(n.id)}" aria-label="Open ${escapeHtml(n.name)}"><strong>${escapeHtml(n.name)}</strong></button><small>${escapeHtml(JSON.parse(n.runners).join(', ') || 'No runners detected')} · ${n.occupied ?? 0} / ${n.capacity} occupied</small>${policySummary(n)}</span>${status(n.enrolled === 0 ? 'revoked' : n.connected_before === 0 ? 'never_connected' : state.now - n.last_seen < 15 ? 'online' : 'offline')}<button data-capacity="${escapeHtml(n.id)}" class="secondary" ${n.connected_before === 0 ? 'disabled title="Capacity can be changed after the worker first connects"' : ''}>Set capacity</button>${n.enrolled === 0 ? '' : `<button data-revoke="${escapeHtml(n.id)}" class="secondary">Revoke</button>`}</div>`).join('')}</div>` : '<div class="empty"><h3>No nodes connected</h3><p>Start a worker to make it available here.</p></div>');
    html = enrollmentRequests() + html;
  } else {
    html = `<div class="section-heading"><div><h2>Projects</h2><p>Repositories available for agent work.</p></div><span class="count">${state.projects.length} total</span></div>` + (state.projects.length ? `<div class="project-list">${state.projects.map(projectCard).join('')}</div>` : '<div class="empty"><h3>No projects yet</h3><p>Add a project and repository to get started.</p><button class="secondary" id="empty-action">Add a project</button></div>');
  }
  if(view === 'queue') { const pending=(state.assignments || []).filter(a => ['queued','preparing','unknown'].includes(a.state)); if(pending.length) html = `<section class="setup-queue"><h2>Environment setup</h2>${pending.map(assignmentCard).join('')}</section>` + html; }
  $('#content').innerHTML = html;
  document.querySelectorAll('[data-job]').forEach(b => b.onclick = () => {
    const id = selected === b.dataset.job ? null : b.dataset.job;
    clearSelection(); selected = id; render();
    if (selected) loadTurns().then(() => Promise.all([loadOutputs(),loadApprovals()])).catch(showError);
  });
  if ($('#project-filter')) $('#project-filter').onchange = event => { projectFilter = event.target.value; resetWorkspacePage(); refresh(); };
  if ($('#node-filter')) $('#node-filter').onchange = event => { nodeFilter = event.target.value; resetWorkspacePage(); refresh(); };
  document.querySelectorAll('[data-work-page]').forEach(b => b.onclick = () => changeWorkspacePage(b.dataset.workPage));
  document.querySelectorAll('[data-turn-page]').forEach(b => b.onclick = () => changeTurnPage(b.dataset.turnPage).catch(showError));
  if ($('#empty-action')) $('#empty-action').onclick = () => $('#project-dialog').showModal();
  document.querySelectorAll('[data-enrollment]').forEach(b => b.onclick = async () => {
    const request = (state.enrollments || []).find(r => r.id === b.dataset.enrollment);
    if (!request) return;
    const approved = b.dataset.decision === 'approved';
    if (!approved && !window.confirm(`Reject the request from ${request.name}?`)) return;
    b.disabled = true;
    try { await api('node-pairing/decide', {id:request.id, code:request.code, decision:b.dataset.decision}); await refresh(); }
    catch (error) { showError(error); b.disabled = false; }
  });
  document.querySelectorAll('[data-environment]').forEach(b => b.onclick=()=>openEnvironment(b.dataset.environment));
  document.querySelectorAll('[data-assign]').forEach(b => b.onclick=()=>openAssignment(b.dataset.assign));
  document.querySelectorAll('[data-prepare]').forEach(b => b.onclick=async()=>{
    const a=(state.assignments || []).find(a=>a.id===b.dataset.prepare);if(!a)return;
    const stopped=a.state==='unknown';if(!window.confirm(stopped ? 'Inspect the prior setup process on this node first. Confirm it has stopped, then retry setup?' : 'Run the configured project setup again on this node?'))return;
    await act('projects/assign',{project_id:a.project_id,node_id:a.node_id,process_stopped:stopped});
  });
  document.querySelectorAll('[data-unassign]').forEach(b => b.onclick=async()=>{
    const a=(state.assignments || []).find(a=>a.id===b.dataset.unassign);if(a && window.confirm('Unassign this project from the node? Code and retained worktrees are kept.'))await act('projects/unassign',{project_id:a.project_id,node_id:a.node_id});
  });
  document.querySelectorAll('[data-node-open]').forEach(b => b.onclick = () => { NodeUI.open(b.dataset.nodeOpen); render(); });
  if (view === 'nodes') NodeUI.bind();
  document.querySelectorAll('[data-capacity]').forEach(b => b.onclick = () => { const node=state.nodes.find(n=>n.id===b.dataset.capacity), max=nodePolicy(node || {}).max_workers || 64; const value = window.prompt(`Maximum simultaneous jobs (1–${max}; local limit set on the node)`); if (value !== null) act('nodes/capacity', { id:b.dataset.capacity, capacity:Number(value) }); });
  document.querySelectorAll('[data-revoke]').forEach(b => b.onclick = () => { if (window.confirm('Revoke this worker credential? The worker will lose access, including the ability to report running work.')) act('workers/revoke', { id:b.dataset.revoke }); });
  document.querySelectorAll('[data-cleanup]').forEach(b => b.onclick = () => { if (window.confirm('Remove this worktree? Git will refuse if it contains uncommitted changes. The branch will be kept.')) act('cleanup', { id:b.dataset.cleanup }); });
  document.querySelectorAll('[data-cleanup-resolve]').forEach(b => b.onclick = () => { const value = window.prompt('After checking the worker, type removed if the worktree is gone, or retained if it still exists.'); if (value === 'removed' || value === 'retained') act('cleanup/resolve', { id:b.dataset.cleanupResolve, removed:value === 'removed' }); });
  document.querySelectorAll('[data-resolve]').forEach(b => b.onclick = () => { if (window.confirm('Confirm that you have inspected the worker and stopped the agent and its child processes. Otherwise work could overlap.')) act('resolve', { id:b.dataset.resolve, process_stopped:true }); });
  document.querySelectorAll('[data-cancel]').forEach(b => b.onclick = () => act('cancel', { id:b.dataset.cancel }));
  document.querySelectorAll('[data-output-older]').forEach(b => b.onclick = () => changeOutputPage(b.dataset.outputOlder, 'older').catch(showError));
  document.querySelectorAll('[data-output-newer]').forEach(b => b.onclick = () => changeOutputPage(b.dataset.outputNewer, 'newer').catch(showError));
  document.querySelectorAll('[data-output-latest]').forEach(b => b.onclick = () => changeOutputPage(b.dataset.outputLatest, 'latest').catch(showError));
  document.querySelectorAll('[data-approval-id]').forEach(b => b.onclick = async () => {
    approvalGeneration++;
    const section = b.closest('.approval'); section.querySelectorAll('button').forEach(button => { button.disabled = true; });
    try { await api('approval/decide', {id:b.dataset.approvalId, decision:b.dataset.approvalDecision}); document.activeElement?.blur(); await refresh(); }
    catch (error) { await refresh(); showError(error); }
  });
  document.querySelectorAll('[data-question-form]').forEach(form => {
    const id = form.dataset.questionForm;
    form.querySelectorAll('[data-question-index]').forEach(input => { input.oninput = () => { (questionDrafts[id] ||= {})[input.dataset.questionIndex] = input.value; }; });
    form.onsubmit = async event => {
      event.preventDefault();
      const request = Object.values(approvalCache).flat().find(item => item.id === id && item.kind === 'question' && !item.decision);
      if (!request) { showError(Error('This question is no longer active.')); return; }
      const answers = Object.create(null);
      for (const [index, question] of request.details.questions.entries()) {
        const answer = String(questionDrafts[id]?.[index] || '').trim();
        if (!answer) { showError(Error('Answer every question.')); return; }
        answers[question.question] = answer;
      }
      form.querySelectorAll('button').forEach(button => { button.disabled = true; });
      approvalGeneration++;
      try { await api('approval/answer', {id, answers}); delete questionDrafts[id]; document.activeElement?.blur(); await refresh(); }
      catch (error) { form.querySelectorAll('button').forEach(button => { button.disabled = false; }); showError(error); }
    };
  });
  document.querySelectorAll('[data-follow]').forEach(b => b.onclick = () => { followTarget = b.dataset.follow; followDraft = ''; render(); document.querySelector('[data-follow-form] textarea')?.focus(); });
  document.querySelectorAll('[data-close-follow]').forEach(b => b.onclick = () => { followTarget = null; followDraft = ''; render(); });
  document.querySelectorAll('[data-follow-form]').forEach(form => {
    form.querySelector('textarea').oninput = event => { followDraft = event.target.value; };
    form.onsubmit = async event => { event.preventDefault(); const prompt = String(new FormData(form).get('prompt') || ''); if (!prompt.trim()) return; try { await api('followup', {id:form.dataset.followForm,prompt}); document.activeElement?.blur(); followTarget = null; followDraft = ''; workspaceCursor=null;workspaceHistory=[];workspaceGeneration++;turnCursor=null;turnHistory=[];detailGeneration++;await refresh(); } catch (error) { showError(error); } };
  });
}
function showError(error) { if (error.message === 'Session ended.') return; const target = document.querySelector('dialog[open] .dialog-error') || $('#notice'); target.textContent = error.message; }
async function loadTurns() {
  if (!selected) return;
  const id = selected, mode = view, generation = detailGeneration, request = ++turnRequest;
  const page = await api('conversation-page', {id, before:turnCursor, single:mode === 'queue'});
  if (selected !== id || view !== mode || generation !== detailGeneration || request !== turnRequest) return;
  const changed = JSON.stringify(turnPage) !== JSON.stringify(page); turnPage = page;
  const visible = new Set(page.jobs.map(job => job.id));
  for (const key of Object.keys(outputCache)) if(!visible.has(key)) delete outputCache[key];
  if(changed) renderWhenNotEditing();
}
async function changeWorkspacePage(direction) {
  if(direction === 'older') { if(!state.has_more) return; workspaceHistory.push(workspaceCursor); workspaceCursor = state.next_before; }
  else if(direction === 'newer') { if(!workspaceHistory.length)return; workspaceCursor=workspaceHistory.pop(); }
  else {workspaceHistory=[];workspaceCursor=null;}
  workspaceGeneration++; clearSelection(); await refresh();
}
async function changeTurnPage(direction) {
  if(direction === 'older') { if(!turnPage?.has_more)return;turnHistory.push(turnCursor);turnCursor=turnPage.next_before; }
  else if(direction === 'newer') {if(!turnHistory.length)return;turnCursor=turnHistory.pop();}
  else {turnHistory=[];turnCursor=null;}
  detailGeneration++;turnPage=null;outputCache={};approvalCache={};approvalGeneration++;render();
  await loadTurns(); await Promise.all([loadOutputs(),loadApprovals()]);
}
async function loadOutputs() {
  const current = selected, mode = view, generation = detailGeneration, request = ++outputRequest;
  const jobs = turnPage?.jobs || [];
  let changed = false;
  for (const job of jobs) {
    if (outputCache[job.id]?.history?.length) continue;
    const page = await api('output-page', {id:job.id});
    if (selected !== current || view !== mode || generation !== detailGeneration || request !== outputRequest) return;
    if (outputCache[job.id]?.history?.length) continue;
    const next = {...page, history:[]};
    if (JSON.stringify(outputCache[job.id]) !== JSON.stringify(next)) { outputCache[job.id] = next; changed = true; }
  }
  if (changed) renderWhenNotEditing();
}
async function loadApprovals() {
  const current = selected, currentView = view, generation = ++approvalGeneration;
  const jobs = turnPage?.jobs || [];
  const approvals = {};
  for (const job of jobs.filter(job => job.state === 'running')) approvals[job.id] = await api('approval/list', {id:job.id});
  if (selected !== current || view !== currentView || generation !== approvalGeneration) return;
  if (JSON.stringify(approvalCache) !== JSON.stringify(approvals)) { approvalCache = approvals; renderWhenNotEditing(); }
}
async function changeOutputPage(id, direction) {
  const current = selected, old = outputCache[id];
  if (!old) return;
  const history = [...old.history];
  let before;
  if (direction === 'older') { if (!old.has_more) return; history.push(old.before ?? null); before = old.next_before; }
  else if (direction === 'newer') { if (!history.length) return; before = history.pop(); }
  else { history.length = 0; before = null; }
  const page = await api('output-page', {id, before});
  if (selected !== current || outputCache[id] !== old) return;
  outputCache[id] = {...page, before:before ?? null, history};
  render();
}
function fingerprint(data) {
  return JSON.stringify({projects:data.projects,jobs:data.jobs,total:data.total,has_more:data.has_more,enrollments:data.enrollments,assignments:data.assignments,nodes:data.nodes.map(({last_seen,...node}) => ({...node,online:data.now-last_seen<15}))});
}
async function refresh() {
  const generation = workspaceGeneration, request = ++workspaceRequest;
  try {
    const before = fingerprint(state);
    const next = await api('workspace', {mode:AgentUI.handles(view)?'projects':view, before:workspaceCursor, project_id:projectFilter, node_id:nodeFilter, selected});
    if(generation !== workspaceGeneration || request !== workspaceRequest) return;
    if(next.pinned) next.jobs.push({...next.pinned, pinned:true});
    state = next; $('#notice').textContent = '';
    $('#connection').textContent = 'Connected'; $('#connection').classList.remove('disconnected');
    if (AgentUI.handles(view)) { await AgentUI.refresh(view); return; }
    if (!$('#content').innerHTML || before !== fingerprint(state)) renderWhenNotEditing();
    if (view === 'nodes' && NodeUI.isOpen()) await NodeUI.refresh();
    if (selected) { await loadTurns(); await loadOutputs(); await loadApprovals(); }
  } catch (error) {
    if(generation !== workspaceGeneration || request !== workspaceRequest)return;
    if (token && error.message !== 'Session ended.') { $('#connection').textContent = 'Controller unavailable. Showing previously received data; actions require a connection.'; $('#connection').classList.add('disconnected'); }
    showError(error);
  }
}
async function act(path, body) { try { await api(path, body); await refresh(); } catch (error) { showError(error); } }
document.querySelectorAll('nav button').forEach(b => b.onclick = () => { view = b.dataset.view; NodeUI.close(); resetWorkspacePage(); state.jobs = []; render(); refresh(); });
function updateNodeChoices() {
  const form = $('#jobform');
  const project = form.elements.project_id.value, runner = form.elements.runner.value;
  const select = form.elements.node_id, previous = select.value;
  const unavailable = [];
  let eligibleCount = 0;
  select.innerHTML = '<option value="">Automatic</option>' + state.nodes.map(node => {
    const missing = [];
    const assignment=(state.assignments || []).find(a=>a.node_id===node.id && a.project_id===project && a.state==='ready');
    const environment=state.projects.find(p=>p.id===project)?.environment;
    if (!JSON.parse(node.runners).includes(runner) || environment?.mode==='container' && !(assignment?.runners || []).includes(runner)) missing.push('agent unavailable');
    if (environment && !assignment) missing.push('project setup not ready');
    if (!JSON.parse(node.eligible).includes(project)) missing.push('checkout missing or invalid');
    const offline = state.now - node.last_seen >= 15;
    if (missing.length) unavailable.push(`${node.name}: ${missing.join(', ')}`); else eligibleCount++;
    const note = missing.length ? missing.join(', ') : offline ? 'offline; work will wait' : 'available';
    return `<option value="${escapeHtml(node.id)}" ${missing.length ? 'disabled' : ''}>${escapeHtml(node.name)} — ${escapeHtml(note)}</option>`;
  }).join('');
  if (previous && ![...select.options].some(option => option.value === previous)) {
    const missing = new Option('Previously selected node is unavailable', previous, false, true);
    missing.disabled = true; select.add(missing);
  }
  if ([...select.options].some(option => option.value === previous)) select.value = previous;
  const summary = state.nodes.length ? `${eligibleCount} node${eligibleCount === 1 ? '' : 's'} with a reported checkout and agent.` : 'No nodes have connected yet.';
  $('#node-eligibility').textContent = summary + (unavailable.length ? ` Unavailable: ${unavailable.join('; ')}.` : '') + (select.selectedOptions[0]?.disabled ? ' The selected node is no longer eligible; choose another node or Automatic.' : '') + ' Status refreshes as workers report.';
}
$('#jobform select[name=project_id]').addEventListener('change', updateNodeChoices);
$('#jobform select[name=runner]').addEventListener('change', updateNodeChoices);
$('#new').onclick = () => {
  if (AgentUI.handles(view)) { AgentUI.create(); return; }
  if (view === 'nodes') { $('#workerform').hidden = false; $('#worker-result').hidden = true; $('#worker-dialog').showModal(); return; }
  if (view === 'projects' || !state.projects.length) { $('#project-dialog').showModal(); return; }
  $('#jobform select[name=project_id]').innerHTML = state.projects.map(p => `<option value="${escapeHtml(p.id)}">${escapeHtml(p.name)} / ${escapeHtml(p.repository)}</option>`).join('');
  updateNodeChoices();
  $('#compose').showModal();
};
document.querySelectorAll('.close').forEach(b => b.onclick = () => { const dialog = b.closest('dialog'); dialog.close(); dialog.querySelectorAll('.dialog-error').forEach(e => e.textContent = ''); if (dialog.id === 'worker-dialog') $('#worker-token').value = ''; if (dialog.id === 'compose') render(); });
$('#jobform').onsubmit = async event => { event.preventDefault(); if (event.target.elements.node_id.selectedOptions[0]?.disabled) { showError(Error('The selected node is no longer eligible. Choose another node or Automatic.')); return; } try { await api('jobs', Object.fromEntries(new FormData(event.target))); event.target.reset(); $('#compose').close(); view = 'queue'; resetWorkspacePage(); await refresh(); } catch (error) { showError(error); } };
$('#projectform').onsubmit = async event => { event.preventDefault(); try { await api('projects', Object.fromEntries(new FormData(event.target))); event.target.reset(); $('#project-dialog').close(); await refresh(); } catch (error) { showError(error); } };
function environmentFields() {
  const f=$('#environmentform'),mode=f.elements.mode.value;
  $('#environment-windows').hidden=mode==='container';$('#environment-container').hidden=mode!=='container';$('#environment-hybrid').hidden=mode!=='hybrid';
  f.elements.image.required=mode==='container';f.elements.compose.required=mode==='hybrid';
}
function openEnvironment(id) {
  const p=state.projects.find(p=>p.id===id);if(!p)return;
  const f=$('#environmentform');f.reset();f.elements.project_id.value=id;
  $('#environment-project').textContent=`${p.name} / ${p.repository}`;
  for(const key of ['source','ref','mode','windows_setup','unix_setup','image','compose'])if(p.environment?.[key]!==undefined)f.elements[key].value=p.environment[key];
  environmentFields();$('#environment-dialog').showModal();
}
function assignmentReason(node,p) {
  const policy=nodePolicy(node),c=p.environment;
  if(!policy.project_checkout)return 'Enable project checkouts in the node app';
  if(policy.projects?.length && !policy.projects.includes(p.name))return 'Project is not allowed by this node';
  if(c.mode!=='native' && !policy.containers)return 'Docker is blocked by this node';
  const script=c.mode==='container' || policy.platform!=='windows' ? c.unix_setup : c.windows_setup;
  if(script && !policy.setup_scripts)return 'Setup scripts are blocked by this node';
  return '';
}
function openAssignment(id) {
  const p=state.projects.find(p=>p.id===id);if(!p?.environment)return;
  const f=$('#assignmentform');f.elements.project_id.value=id;$('#assignment-project').textContent=`${p.name} / ${p.repository} · ${p.environment.mode}`;
  f.elements.node_id.innerHTML=state.nodes.filter(n=>n.enrolled!==0).map(n=>{const reason=assignmentReason(n,p);return `<option value="${escapeHtml(n.id)}" ${reason ? 'disabled' : ''}>${escapeHtml(n.name)}${reason ? ' — '+escapeHtml(reason) : ''}</option>`}).join('');
  $('#assignment-dialog').showModal();
}
$('#environmentform').elements.mode.onchange=environmentFields;
$('#environmentform').onsubmit=async event=>{event.preventDefault();try{await api('projects/environment',Object.fromEntries(new FormData(event.target)));$('#environment-dialog').close();await refresh();}catch(error){showError(error);}};
$('#assignmentform').onsubmit=async event=>{event.preventDefault();const body=Object.fromEntries(new FormData(event.target));if(!body.node_id){showError(Error('Enable the required permissions in the target node app first.'));return;}try{await api('projects/assign',body);$('#assignment-dialog').close();await refresh();}catch(error){showError(error);}};
$('#workerform').onsubmit = async event => { event.preventDefault(); try { const result = await api('workers/enroll', Object.fromEntries(new FormData(event.target))); $('#workerform').hidden = true; $('#worker-result').hidden = false; $('#worker-token').value = result.token; await refresh(); } catch (error) { showError(error); } };
$('#sign-out').onclick = () => {
  if (localStorage.getItem('xenia-device-token')) fetch('/api/pairing/end', {method:'POST', headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:'{}'}).catch(() => {});
  localStorage.removeItem('xenia-device-token');
  resetWorkspacePage(); authGeneration++; token = ''; sessionStorage.removeItem('xenia-token');
  state = { projects: [], nodes: [], jobs: [], now: 0 }; selected = null;
  outputCache = {}; approvalCache = {}; questionDrafts = {}; approvalGeneration++;
  AgentUI.reset();
  followTarget = null; followDraft = ''; projectFilter = ''; nodeFilter = '';
  for (const dialog of document.querySelectorAll('dialog[open]')) dialog.close();
  for (const form of document.querySelectorAll('form')) form.reset();
  $('#worker-token').value = ''; $('#notice').textContent = '';
  document.querySelectorAll('.dialog-error').forEach(error => { error.textContent = ''; });
  $('#connection').textContent = 'Signed out'; $('#connection').classList.remove('disconnected');
  view = 'conversations'; render(); $('#auth').showModal();
};
$('#authform').onsubmit = event => { event.preventDefault(); stopPairScan(); authGeneration++; localStorage.removeItem('xenia-device-token'); token = new FormData(event.target).get('token'); sessionStorage.setItem('xenia-token', token); event.target.reset(); $('#auth').close(); refresh(); };
if ('serviceWorker' in navigator) navigator.serviceWorker.register('/sw.js').catch(() => {});
async function redeemPairing(code) {
  $('#connection').textContent = 'Pairing this device…';
  return api('pairing/redeem', {code}).then(result => {
    stopPairScan(); authGeneration++; token = result.token; localStorage.setItem('xenia-device-token', token);
    sessionStorage.removeItem('xenia-token'); if ($('#auth').open) $('#auth').close(); refresh();
  }).catch(error => { $('#auth').showModal(); showError(error); });
}
function redeemPairingLink(value) {
  const link = new URL(value);
  const code = new URLSearchParams(link.hash.slice(1)).get('pair');
  if (link.origin !== location.origin || !/^[a-f0-9]{64}$/.test(code || '')) throw Error('Use a fresh pairing link for this controller.');
  return redeemPairing(code);
}
$('#scan-pair').onclick = () => { $('#auth .dialog-error').textContent = ''; startPairScan(value => redeemPairingLink(value), showError); };
$('#scan-stop').onclick = stopPairScan;
$('#auth').addEventListener('close', stopPairScan);
$('#pair-linkform').onsubmit = event => {
  event.preventDefault();
  try { stopPairScan(); redeemPairingLink(new FormData(event.target).get('link')); event.target.reset(); }
  catch(error) {showError(error);}
};
// Signs in with no typing when Xenia sits behind tailscale serve and trusts this Tailscale login.
// Asked once per page load by itself; the button in the sign-in dialog asks again.
let tailscaleTried = false;
async function signInWithTailscale() {
  tailscaleTried = true;
  const generation = ++authGeneration;
  $('#connection').textContent = 'Signing in with Tailscale…';
  $('#tailscale-status').textContent = 'Signing in with Tailscale…';
  let result = null, reason = 'Xenia could not sign you in with Tailscale just now. Try again, or use the controller token.';
  try {
    const status = await (await fetch('/api/pairing/tailscale')).json();
    if (!status.available) throw Error(status.error || reason);
    const response = await fetch('/api/pairing/tailscale', {method:'POST', headers:{'Content-Type':'application/json'}, body:'{}'});
    const body = await response.json().catch(() => ({}));
    if (response.ok && body.token) result = body; else if (body.error) reason = body.error;
  } catch (error) { if (error?.message) reason = error.message; }
  if (generation !== authGeneration) return;
  if (result) {
    token = result.token; localStorage.setItem('xenia-device-token', token); sessionStorage.removeItem('xenia-token');
    $('#tailscale-status').textContent = 'Signed in with Tailscale.';
    stopPairScan(); if ($('#auth').open) $('#auth').close(); refresh();
    return;
  }
  $('#tailscale-status').textContent = reason;
  $('#connection').textContent = 'Signed out';
  if (!$('#auth').open) $('#auth').showModal();
}
$('#tailscale-signin').onclick = () => signInWithTailscale();
window.addEventListener('hashchange', () => { const code = takePairingCode(); if (code) redeemPairing(code); });
if (pairingCode) redeemPairing(pairingCode);
else if (!token) signInWithTailscale(); else refresh();
function eligibilityFingerprint(data) {
  return JSON.stringify(data.nodes.map(n => ({id:n.id,name:n.name,runners:n.runners,eligible:n.eligible,online:data.now-n.last_seen<15})));
}
async function refreshComposer() {
  try {
    const before = eligibilityFingerprint(state), generation = workspaceGeneration;
    const next = await api('workspace', {mode:'projects'});
    if(generation !== workspaceGeneration)return;
    state = {...state,projects:next.projects,nodes:next.nodes,now:next.now};
    $('#connection').textContent = 'Connected'; $('#connection').classList.remove('disconnected');
    if (before !== eligibilityFingerprint(state)) updateNodeChoices();
  } catch (error) { if (token && error.message !== 'Session ended.') { $('#connection').textContent = 'Controller unavailable. Showing previously received data; actions require a connection.'; $('#connection').classList.add('disconnected'); } showError(error); }
}
setInterval(() => {
  if (!token || document.hidden) return;
  if ($('#compose').open) refreshComposer();
  else if (!document.querySelector('dialog[open]')) refresh();
}, 5000);

let pairingTimer;
async function loadPairedDevices() {
  const devices = await api('pairing/devices', {});
  $('#paired-devices').replaceChildren();
  if (!devices.length) { $('#paired-devices').textContent = 'No paired devices.'; return; }
  for (const device of devices) {
    const row = document.createElement('p'), button = document.createElement('button');
    row.textContent = 'Paired ' + new Date(device.created * 1000).toLocaleString() + ' ';
    button.className = 'secondary'; button.textContent = 'Revoke';
    button.onclick = async () => { try { await api('pairing/revoke', {id:device.id}); await loadPairedDevices(); } catch(error) {showError(error);} };
    row.append(button); $('#paired-devices').append(row);
  }
}
$('#pair-phone').onclick = () => {
  $('#pair-form').hidden = false; $('#pair-result').hidden = true;
  $('#pair-form input').value = location.protocol === 'https:' ? location.origin : localStorage.getItem('xenia-pair-origin') || '';
  $('#pair-dialog').showModal(); loadPairedDevices().catch(showError);
};
$('#pair-form').onsubmit = async event => {
  event.preventDefault(); const origin = String(new FormData(event.target).get('origin') || '').trim();
  const button = event.submitter; button.disabled = true;
  try {
    const result = await api('pairing/create', {origin});
    if (!$('#pair-dialog').open) { await api('pairing/cancel', {}); return; }
    $('#pair-link').value = result.url;
    localStorage.setItem('xenia-pair-origin', origin);
    $('#pair-qr').src = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(result.svg);
    $('#pair-form').hidden = true; $('#pair-result').hidden = false;
    clearInterval(pairingTimer);
    const tick = () => { const seconds = Math.max(0, result.expires - Math.floor(Date.now()/1000)); $('#pair-expiry').textContent = seconds ? 'Scan within ' + seconds + ' seconds. This code works once.' : 'Code expired. Generate another code.'; if(!seconds) {$('#pair-qr').removeAttribute('src');clearInterval(pairingTimer);} };
    tick(); pairingTimer = setInterval(tick, 1000);
  } catch(error) {showError(error);} finally {button.disabled = false;}
};
$('#pair-new').onclick = () => {api('pairing/cancel',{}).catch(showError);clearInterval(pairingTimer); $('#pair-qr').removeAttribute('src');$('#pair-result').hidden=true;$('#pair-form').hidden=false;loadPairedDevices().catch(showError);};
$('#pair-dialog').addEventListener('close', () => {clearInterval(pairingTimer);$('#pair-qr').removeAttribute('src');$('#pair-link').value='';api('pairing/cancel',{}).catch(()=>{});});
