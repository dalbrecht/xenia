// Node detail: what a worker machine reported about itself (Inventory tab).
const NodeUI = (() => {
  let openId = null, data = null, shown = '', failure = '', request = 0, rescanning = false;
  const e = value => escapeHtml(value);
  const gb = bytes => bytes == null ? null : `${Math.round(bytes / 1e9)} GB`;
  const ago = (then, now) => {
    const seconds = Math.max(0, now - then);
    if (seconds < 60) return 'just now';
    if (seconds < 3600) return `${Math.round(seconds / 60)} min ago`;
    if (seconds < 86400) return `${Math.round(seconds / 3600)} h ago`;
    return `${Math.round(seconds / 86400)} d ago`;
  };
  function open(id) { openId = id; data = null; shown = ''; failure = ''; rescanning = false; load(); }
  function close() { openId = null; data = null; shown = ''; failure = ''; request++; }
  async function load() {
    const id = openId, current = ++request;
    if (!id) return;
    try {
      const next = await api('nodes/inventory', {node_id:id});
      if (current !== request || id !== openId) return;
      const key = JSON.stringify(next.inventory) + next.reported_at + next.rescan_requested_at;
      data = next; failure = '';
      if (next.rescan_requested_at == null) rescanning = false;
      if (key !== shown) { shown = key; renderWhenNotEditing(); }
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
  function html(node, now) {
    if (!node) return `<div class="empty"><h3>This node is no longer enrolled</h3><p>Go back to Nodes to see the current workers.</p><button class="secondary" data-node-back>Back to Nodes</button></div>`;
    const online = now - node.last_seen < 15;
    const policy = nodePolicy(node);
    const header = `<p class="breadcrumb"><button class="link-button" data-node-back>Nodes</button> <span aria-hidden="true">/</span></p>`
      + `<div class="section-heading node-heading"><div><h2>${e(node.name)}</h2><p>${status(node.enrolled === 0 ? 'revoked' : node.connected_before === 0 ? 'never_connected' : online ? 'online' : 'offline')} ${e(node.occupied ?? 0)} of ${e(node.capacity)} running${policy.platform ? ` · ${e(policy.platform)}` : ''}</p></div></div>`
      + `<div class="node-tabs" role="tablist" aria-label="Node sections"><button role="tab" aria-selected="true" class="selected">Inventory</button></div>`;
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
    document.querySelectorAll('[data-inventory-add]').forEach(b => b.onclick = () => {
      const form = $('#projectform');
      form.elements.name.value = b.dataset.inventoryAdd; form.elements.repository.value = b.dataset.repository;
      $('#project-dialog').showModal();
    });
  }
  return {open, close, refresh: load, html, bind, isOpen: () => openId !== null, id: () => openId};
})();
