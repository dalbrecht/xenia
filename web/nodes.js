// Node detail: what a worker machine reported about itself (Inventory), its queues (Queues) and a
// shell on it (Terminal, in terminal.js).
const NodeUI = (() => {
  let openId = null, data = null, shown = '', failure = '', request = 0, rescanning = false;
  let tab = 'inventory', queues = null, queueNote = '', queueFailure = '';
  // Bulk selections not applied yet, kept across background renders: project id or '*' to mode.
  let drafts = {};
  const e = value => escapeHtml(value);
  const gb = bytes => bytes == null ? null : `${Math.round(bytes / 1e9)} GB`;
  const ago = (then, now) => {
    const seconds = Math.max(0, now - then);
    if (seconds < 60) return 'just now';
    if (seconds < 3600) return `${Math.round(seconds / 60)} min ago`;
    if (seconds < 86400) return `${Math.round(seconds / 3600)} h ago`;
    return `${Math.round(seconds / 86400)} d ago`;
  };
  function open(id) { openId = id; data = null; shown = ''; failure = ''; rescanning = false; tab = 'inventory'; queues = null; queueNote = ''; queueFailure = ''; drafts = {}; load(); }
  function close() { openId = null; data = null; shown = ''; failure = ''; request++; TerminalUI.leave(); }
  async function load() {
    const id = openId, current = ++request;
    if (!id) return;
    try {
      const [next, grid] = await Promise.all([api('nodes/inventory', {node_id:id}), api('nodes/queues', {})]);
      if (current !== request || id !== openId) return;
      const key = JSON.stringify(next.inventory) + next.reported_at + next.rescan_requested_at + JSON.stringify(grid.cells) + JSON.stringify(grid.nodes);
      data = next; queues = grid; failure = '';
      if (next.rescan_requested_at == null) rescanning = false;
      if (key !== shown) { shown = key; renderWhenNotEditing(); }
      if (tab === 'terminal') TerminalUI.refresh();
    } catch (error) {
      if (current !== request || id !== openId) return;
      failure = `Could not load this node's inventory: ${error.message} Check the connection and select Rescan to try again.`;
      renderWhenNotEditing();
    }
  }
  function card(title, lines) {
    return `<section class="inventory-card"><h3>${e(title)}</h3>${lines.length ? `<ul>${lines.map(l => `<li>${l}</li>`).join('')}</ul>` : '<p class="form-help">Nothing found.</p>'}</section>`;
  }
  function machineLines(m) {
    const cpu = m.cpu || {};
    return [
      [cpu.brand, cpu.logical_cores ? `${cpu.logical_cores} cores` : null].filter(Boolean).map(e).join(' · '),
      [gb(m.memory_total_bytes) && `${gb(m.memory_total_bytes)} memory`, m.disk_free_bytes != null && `${gb(m.disk_free_bytes)} free of ${gb(m.disk_total_bytes)}`].filter(Boolean).map(e).join(' · '),
      [m.os_version || m.os, m.arch].filter(Boolean).map(e).join(' · '),
      [m.host_name && `host ${m.host_name}`, m.user && `user ${m.user}`].filter(Boolean).map(e).join(' · '),
    ].filter(Boolean);
  }
  function linkedProject(r) {
    return (state.projects || []).find(p => p.name === r.project && p.repository === r.repository);
  }
  function repositoryState(r) {
    const parts = [];
    parts.push(r.changed_files == null ? 'changes unknown' : r.changed_files ? `<span class="inventory-warning">${e(r.changed_files)} uncommitted ${r.changed_files === 1 ? 'file' : 'files'}</span>` : 'clean');
    if (r.behind != null) parts.push(`${e(r.behind)} behind`);
    if (r.ahead) parts.push(`${e(r.ahead)} ahead`);
    return parts.join(' · ');
  }
  function inventoryHtml(inv) {
    const agents = (inv.agents || []).map(a => `${e(a.name)} ${e(a.version || 'version unknown')}`);
    const apps = (inv.apps || []).map(a => `${e(a.name)}${a.version ? ` ${e(a.version)}` : ''}`);
    const tools = inv.tools || [], repos = inv.repositories || [];
    return `<div class="inventory-grid">${card('Machine', machineLines(inv.machine || {}))}${card('Agent CLIs', agents)}${card('IDEs and apps', apps)}</div>`
      + `<section class="inventory-table"><h3>Toolchains</h3>${tools.length ? `<div class="table-scroll"><table><thead><tr><th scope="col">Tool</th><th scope="col">Version</th><th scope="col">Location</th></tr></thead><tbody>${tools.map(t => `<tr><td>${e(t.name)}</td><td>${e(t.version || 'unknown')}</td><td class="path">${e(t.path)}</td></tr>`).join('')}</tbody></table></div>` : '<p class="form-help">No known tools were found on the worker\'s PATH.</p>'}</section>`
      + `<section class="inventory-table"><h3>Checked-out repositories</h3><p class="form-help">Under ${e(inv.projects_root)}</p>${repos.length ? `<div class="table-scroll"><table><thead><tr><th scope="col">Project</th><th scope="col">Repository</th><th scope="col">Branch</th><th scope="col">State</th><th scope="col">Controller project</th></tr></thead><tbody>${repos.map(r => `<tr><td><strong>${e(r.project)}</strong></td><td>${e(r.repository)}<small class="path">${e(r.remote || 'no remote')}</small></td><td>${e(r.branch || 'unknown')}</td><td>${repositoryState(r)}</td><td>${linkedProject(r) ? 'Linked' : r.usable === false ? `<span class="form-help">Move it to ${e(r.project)}/${e(r.repository)} under the projects root to add it</span>` : `<button class="secondary" data-inventory-add="${e(r.project)}" data-repository="${e(r.repository)}">Add as project</button>`}</td></tr>`).join('')}</tbody></table></div>` : '<p class="form-help">No git checkouts were found.</p>'}</section>`;
  }

  const MODES = [['off', 'Off'], ['on', 'On'], ['auto', 'Auto']];
  const STATE_TEXT = {blocked: 'Blocked on the machine', not_checked_out: 'Not checked out'};
  function modeSelect(value, label, attrs) {
    return `<select class="queue-select" aria-label="${e(label)}" ${attrs}>${MODES.map(([v, t]) => `<option value="${v}"${v === value ? ' selected' : ''}>${t}</option>`).join('')}</select>`;
  }
  function cellFor(nodeId, projectId) { return (queues?.cells || []).find(c => c.node_id === nodeId && c.project_id === projectId); }
  function lastChange(c) {
    if (!c.updated) return '<span class="form-help">Default for the project</span>';
    return `${e(c.updated_by === 'controller' ? 'Controller' : c.updated_by === 'machine' ? 'On the machine' : c.updated_by)} · ${e(ago(c.updated, queues.now))}`;
  }
  function queuesHtml(node) {
    if (queueFailure && !queues) return `<p class="error" role="alert">${e(queueFailure)}</p>`;
    if (!queues) return '<p class="form-help" role="status">Loading queues…</p>';
    const policy = nodePolicy(node), max = policy.max_workers || 64;
    const projects = queues.projects || [], nodes = queues.nodes || [];
    const explain = `<div class="inventory-grid"><section class="inventory-card"><h3>Allowed on this machine</h3><p>The ceiling, set on the machine itself. The controller can turn a queue off or back on inside it, never past it.</p></section>`
      + `<section class="inventory-card"><h3>Queue: Off, On, Auto</h3><p>Off takes no new work. On takes work you send. Auto also lets this node's Monti workers pick up ready tickets.</p></section></div>`;
    const status = (queueFailure ? `<p class="error" role="alert">${e(queueFailure)}</p>` : '') + (queueNote ? `<p class="form-help" role="status">${e(queueNote)}</p>` : '');
    const stepper = `<span class="queue-stepper">Runs at a time <button class="secondary" data-queue-capacity="-1" aria-label="Fewer runs at a time" ${node.capacity <= 1 ? 'disabled' : ''}>−</button><strong>${e(node.capacity)}</strong><button class="secondary" data-queue-capacity="1" aria-label="More runs at a time" ${node.capacity >= max ? 'disabled' : ''}>+</button><span class="form-help">machine max ${e(max)}</span></span>`;
    const rows = projects.map(p => {
      const c = cellFor(node.id, p.id) || {state: 'not_checked_out'};
      const allowed = c.state === 'blocked' ? `<span class="inventory-warning">${STATE_TEXT.blocked}</span>` : c.state === 'not_checked_out' ? 'Not checked out' : 'Yes';
      const control = c.state === 'ready' ? modeSelect(c.mode, `${p.name} queue`, `data-queue-node="${e(node.id)}" data-queue-project="${e(p.id)}"`)
        : `<span class="form-help">${c.state === 'blocked' ? 'Allow it on the machine first' : 'Assign and prepare it in Projects first'}</span>`;
      return `<tr><td><strong>${e(p.name)}</strong></td><td>${allowed}</td><td>${control}</td><td>${e(c.automatic_runs_today ?? 0)}</td><td>${c.state === 'ready' ? lastChange(c) : '—'}</td></tr>`;
    }).join('');
    const local = `<section class="inventory-table queue-table"><div class="queue-heading"><h3>Queues on this node</h3>${stepper}</div>${projects.length ? `<div class="table-scroll"><table><thead><tr><th scope="col">Project</th><th scope="col">Allowed here</th><th scope="col">Queue</th><th scope="col">Automatic runs today</th><th scope="col">Last change</th></tr></thead><tbody>${rows}</tbody></table></div>` : '<p class="form-help">No projects yet. Add one in Projects.</p>'}</section>`;
    const gridRows = projects.map(p => `<tr><th scope="row">${e(p.name)}</th>${nodes.map(n => {
      const c = cellFor(n.id, p.id);
      return `<td>${c && c.state === 'ready' ? modeSelect(c.mode, `${p.name} on ${n.name}`, `data-queue-node="${e(n.id)}" data-queue-project="${e(p.id)}"`) : `<span class="form-help">${e(STATE_TEXT[c?.state] || 'Not checked out')}</span>`}</td>`;
    }).join('')}<td><span class="queue-apply">${modeSelect(drafts[p.id] || 'auto', `${p.name} on every machine`, `data-queue-row="${e(p.id)}"`)}<button class="secondary" data-queue-apply-row="${e(p.id)}">Apply</button></span></td></tr>`).join('');
    const everything = `<section class="inventory-table queue-table"><div class="queue-heading"><div><h3>Every queue on every machine</h3><p class="form-help">Change one cell, a whole project, or everything at once. Machines that block a project or have not checked it out are skipped.</p></div><span class="queue-apply">Set every queue to ${modeSelect(drafts['*'] || 'auto', 'Every queue on every machine', 'data-queue-all')}<button class="secondary" data-queue-apply-all>Apply to all</button></span></div>`
      + (projects.length && nodes.length ? `<div class="table-scroll"><table><thead><tr><th scope="col">Project</th>${nodes.map(n => `<th scope="col">${e(n.name)}</th>`).join('')}<th scope="col">Every machine</th></tr></thead><tbody>${gridRows}</tbody></table></div>` : '<p class="form-help">Add a project and connect a worker to see the grid.</p>') + '</section>';
    return explain + status + local + everything;
  }
  async function setQueue(body) {
    queueFailure = '';
    try {
      const reply = await api('nodes/queue', body);
      const skipped = (reply.skipped || []).length;
      queueNote = `Set ${reply.changed} ${reply.changed === 1 ? 'queue' : 'queues'}.${skipped ? ` Skipped ${skipped} that the machine blocks or has not checked out.` : ''}`;
    } catch (error) {
      queueNote = '';
      queueFailure = `The queue was not changed: ${error.message}`;
    }
    shown = ''; await load(); render();
  }
  function html(node, now) {
    if (!node) return `<div class="empty"><h3>This node is no longer enrolled</h3><p>Go back to Nodes to see the current workers.</p><button class="secondary" data-node-back>Back to Nodes</button></div>`;
    const online = now - node.last_seen < 15;
    const policy = nodePolicy(node);
    const header = `<p class="breadcrumb"><button class="link-button" data-node-back>Nodes</button> <span aria-hidden="true">/</span></p>`
      + `<div class="section-heading node-heading"><div><h2>${e(node.name)}</h2><p>${status(node.enrolled === 0 ? 'revoked' : node.connected_before === 0 ? 'never_connected' : online ? 'online' : 'offline')} ${e(node.occupied ?? 0)} of ${e(node.capacity)} running${policy.platform ? ` · ${e(policy.platform)}` : ''}${node.paused ? ' · <strong class="inventory-warning">Paused on the machine</strong>' : ''}</p></div></div>`
      + `<div class="node-tabs" role="tablist" aria-label="Node sections">${[['inventory', 'Inventory'], ['queues', 'Queues'], ['terminal', 'Terminal']].map(([id, label]) => `<button role="tab" data-node-tab="${id}" aria-selected="${tab === id}"${tab === id ? ' class="selected"' : ''}>${label}</button>`).join('')}</div>`;
    if (tab === 'queues') return `<div data-node-detail="${e(node.id)}">${header}${queuesHtml(node)}</div>`;
    if (tab === 'terminal') return `<div data-node-detail="${e(node.id)}">${header}${TerminalUI.html(node, now)}</div>`;
    let body;
    if (failure) body = `<p class="error" role="alert">${e(failure)}</p>`;
    else if (!data) body = '<p class="form-help" role="status">Loading inventory…</p>';
    else if (!data.inventory) body = `<div class="empty"><h3>No inventory yet</h3><p>This worker has not reported its machine. Update it to Xenia 0.5 or later; it reports within a minute of starting.</p></div>`;
    else body = inventoryHtml(data.inventory);
    const reported = data?.reported_at ? `Reported ${ago(data.reported_at, data.now)}.` : '';
    const pending = rescanning || data?.rescan_requested_at != null;
    const toolbar = `<div class="inventory-toolbar"><p class="form-help">${e(reported)} Names, versions and repository state only; no file contents or secrets leave the machine.</p><button class="secondary" data-node-rescan ${pending ? 'disabled' : ''}>${pending ? 'Rescan requested…' : 'Rescan'}</button></div>`;
    return `<div data-node-detail="${e(node.id)}">${header}${toolbar}${body}</div>`;
  }
  function bind() {
    document.querySelectorAll('[data-node-back]').forEach(b => b.onclick = () => { close(); render(); });
    const rescan = $('[data-node-rescan]');
    if (rescan) rescan.onclick = async () => {
      rescanning = true; render();
      try { await api('nodes/rescan', {node_id:openId}); await load(); }
      catch (error) { rescanning = false; failure = `Rescan was not requested: ${error.message} Check the connection and try again.`; render(); }
    };
    document.querySelectorAll('[data-node-tab]').forEach(b => b.onclick = () => { tab = b.dataset.nodeTab; render(); });
    if (tab === 'terminal') TerminalUI.bind();
    document.querySelectorAll('select[data-queue-node]').forEach(sel => sel.onchange = () => setQueue({node_id: sel.dataset.queueNode, project_id: sel.dataset.queueProject, mode: sel.value}));
    document.querySelectorAll('select[data-queue-row]').forEach(sel => sel.onchange = () => { drafts[sel.dataset.queueRow] = sel.value; });
    const allSelect = $('select[data-queue-all]');
    if (allSelect) allSelect.onchange = () => { drafts['*'] = allSelect.value; };
    document.querySelectorAll('[data-queue-apply-row]').forEach(b => b.onclick = () => {
      const sel = document.querySelector(`select[data-queue-row="${CSS.escape(b.dataset.queueApplyRow)}"]`);
      setQueue({node_id: null, project_id: b.dataset.queueApplyRow, mode: sel.value});
    });
    const all = $('[data-queue-apply-all]');
    if (all) all.onclick = () => setQueue({node_id: null, project_id: null, mode: $('select[data-queue-all]').value});
    document.querySelectorAll('[data-queue-capacity]').forEach(b => b.onclick = () => {
      const node = state.nodes.find(n => n.id === openId);
      if (node) act('nodes/capacity', {id: openId, capacity: node.capacity + Number(b.dataset.queueCapacity)});
    });
    document.querySelectorAll('[data-inventory-add]').forEach(b => b.onclick = () => {
      const form = $('#projectform');
      form.elements.name.value = b.dataset.inventoryAdd; form.elements.repository.value = b.dataset.repository;
      $('#project-dialog').showModal();
    });
  }
  return {open, close, refresh: load, html, bind, isOpen: () => openId !== null, id: () => openId};
})();
