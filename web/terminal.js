// Node terminal: a shell on the worker machine, relayed by the controller (docs/remote-terminal.md).
// The xterm.js element is created once and moved into each render, so the page's regular
// re-renders never reset a running session.
const TerminalUI = (() => {
  let nodeId = null, status = null, statusError = '', actionError = '', note = '', busy = false, request = 0, life = 0;
  let session = null, ended = null, after = 0, term = null, fit = null, host = null, loading = null;
  let pending = '', sending = false, startedAt = 0;
  const e = value => escapeHtml(value);
  const limits = [[3600, '1 hour'], [86400, '1 day'], [7 * 86400, '7 days'], [30 * 86400, '30 days'], [90 * 86400, '90 days'], [null, 'No limit']];
  const limitLabel = seconds => (limits.find(([value]) => value === seconds) || [null, `${Math.round(seconds / 86400)} days`])[1];
  const endReasons = {ended_in_browser: 'Ended in the browser', exited: 'Ended on the machine', idle: 'Idle for 30 minutes', browser_closed: 'Browser closed', worker_offline: 'Worker went offline'};
  const time = seconds => new Date(seconds * 1000).toLocaleString();
  const duration = seconds => seconds < 60 ? `${seconds} s` : seconds < 3600 ? `${Math.round(seconds / 60)} min` : `${(seconds / 3600).toFixed(1)} h`;

  function loadXterm() {
    if (window.Terminal && window.FitAddon) return Promise.resolve();
    if (loading) return loading;
    const css = document.createElement('link');
    css.rel = 'stylesheet'; css.href = '/vendor/xterm-6.0.0.css';
    document.head.append(css);
    const script = src => new Promise((resolve, reject) => {
      const tag = document.createElement('script');
      tag.src = src; tag.onload = resolve; tag.onerror = () => reject(Error('The terminal could not load. Reload the page and try again.'));
      document.head.append(tag);
    });
    loading = script('/vendor/xterm-6.0.0.js').then(() => script('/vendor/addon-fit-0.11.0.js'));
    loading.catch(() => { loading = null; });
    return loading;
  }

  function theme() {
    const css = getComputedStyle(document.documentElement);
    const value = name => css.getPropertyValue(name).trim();
    return {background: value('--surface-navigation'), foreground: value('--surface-panel'), cursor: value('--surface-panel')};
  }

  function ensureHost() {
    if (host) return host;
    host = document.createElement('div');
    host.className = 'terminal-screen';
    host.setAttribute('aria-label', 'Terminal');
    term = new window.Terminal({cursorBlink: true, fontFamily: 'ui-monospace, Menlo, Consolas, monospace', fontSize: 13, theme: theme(), scrollback: 5000});
    fit = new window.FitAddon.FitAddon();
    term.loadAddon(fit);
    term.open(host);
    term.onData(data => { if (session && !ended) { pending += data; flush(); } });
    window.addEventListener('resize', () => resize());
    return host;
  }

  // Keystrokes go out one request at a time, in order; whatever arrives meanwhile goes in the next.
  async function flush() {
    if (sending || !pending || !session) return;
    sending = true;
    const id = session, data = pending;
    pending = '';
    try { await api('terminal/write', {id, data}); }
    catch (error) { if (id === session) { actionError = `What you typed was not sent: ${error.message}`; paint(); } }
    sending = false;
    if (pending) flush();
  }

  async function resize() {
    if (!fit || !host?.isConnected) return;
    fit.fit();
    if (session && !ended) {
      try { await api('terminal/write', {id: session, cols: term.cols, rows: term.rows}); } catch {}
    }
  }

  async function readLoop(id) {
    while (id === session && !ended) {
      try {
        const out = await api('terminal/read', {id, after});
        if (id !== session) return;
        if (out.dropped) term.write('\r\n[Some earlier output was dropped]\r\n');
        if (out.data) term.write(out.data);
        after = out.next;
        if (out.ended) {
          ended = out.ended;
          term.write(`\r\n[${endReasons[out.ended] || 'Session ended'}]\r\n`);
          refresh();
          return;
        }
      } catch (error) {
        if (id !== session) return;
        ended = 'lost';
        actionError = `The terminal stopped: ${error.message} Open a new session to continue.`;
        paint();
        return;
      }
    }
  }

  async function refresh() {
    const id = nodeId, current = ++request;
    if (!id) return;
    try {
      const next = await api('terminal/status', {node_id: id});
      if (current !== request || id !== nodeId) return;
      status = next; statusError = '';
    } catch (error) {
      if (current !== request || id !== nodeId) return;
      statusError = `Could not check terminal access: ${error.message} Check the connection and try again.`;
    }
    paint();
  }

  async function openSession() {
    // Why: a session that opens after the user left this node must not attach to the next one.
    const node = nodeId, mine = life;
    const abandoned = () => mine !== life || node !== nodeId;
    busy = true; actionError = ''; paint();
    try {
      await loadXterm();
      if (abandoned()) return;
      ensureHost();
      paint();
      fit.fit();
      const opened = await api('terminal/open', {node_id: node, cols: term.cols, rows: term.rows});
      if (abandoned()) { api('terminal/end', {id: opened.id}).catch(() => {}); return; }
      term.reset();
      session = opened.id; ended = null; after = 0; pending = ''; startedAt = Math.floor(Date.now() / 1000);
      busy = false;
      paint();
      term.focus();
      readLoop(session);
      refresh();
    } catch (error) {
      if (abandoned()) return;
      busy = false;
      actionError = `The terminal did not open: ${error.message}`;
      refresh();
    }
  }

  async function endSession(id) {
    try { await api('terminal/end', {id}); }
    catch (error) { actionError = `The session did not end: ${error.message}`; }
    refresh();
  }

  async function setLimit(value) {
    note = ''; actionError = '';
    try {
      const saved = await api('terminal/settings', {max_sign_in_age: value === 'none' ? null : Number(value)});
      note = `Terminal sign-in limit set to ${limitLabel(saved.sign_in_limit).toLowerCase()}.`;
    } catch (error) { actionError = `The sign-in limit was not changed: ${error.message}`; }
    refresh();
  }

  function accessHtml() {
    if (statusError) return `<p class="error" role="alert">${e(statusError)}</p>`;
    if (!status) return '<p class="form-help" role="status">Checking terminal access…</p>';
    const steps = [];
    if (!status.allowed_on_machine) steps.push(`<li><strong>Not allowed on this machine.</strong> On the machine, turn on Allow remote terminal in the Xenia Worker app, or run <code>xenia worker terminal on</code>. The controller cannot turn it on.</li>`);
    else if (!status.worker_connected) steps.push('<li><strong>The worker is not connected for terminals.</strong> Check that it is running; it connects within a few seconds of starting.</li>');
    if (!status.access.ok) steps.push(`<li><strong>${e(status.access.message)}</strong>${status.access.reason === 'terminal_needs_tailscale' ? '' : ' <button class="secondary" data-terminal-signin>Sign in with Tailscale</button>'}</li>`);
    const limit = status.sign_in_limit;
    const choice = `<label class="terminal-limit">Terminal sign-in limit <select data-terminal-limit ${status.access.ok ? '' : 'disabled'}>${limits.map(([value, label]) => `<option value="${value ?? 'none'}"${value === limit ? ' selected' : ''}>${label}</option>`).join('')}</select></label>`;
    const why = steps.length
      ? `<ul class="terminal-steps">${steps.join('')}</ul>`
      : `<p class="form-help">Allowed: this machine allows terminals, you came through Tailscale as ${e(status.access.login)}, and you signed in within the last ${e(limitLabel(limit).toLowerCase())}.</p>`;
    return `<section class="terminal-access"><h3>Access</h3>${why}<p class="form-help">Runs as the worker's user in their home folder. Up to ${status.max_sessions} per machine; ends after ${status.idle_limit / 60} minutes idle. Only who, when and how it ended is logged, never what is typed.</p>${choice}${note ? `<p class="form-help" role="status">${e(note)}</p>` : ''}</section>`;
  }

  function barHtml(now) {
    const live = session && !ended;
    const others = (status?.open || []).filter(s => s.id !== session);
    const canOpen = status?.allowed_on_machine && status?.worker_connected && status?.access.ok && (status.open || []).length < (status.max_sessions || 2);
    const left = live
      ? `<span><strong>Session open</strong> since ${e(new Date(startedAt * 1000).toLocaleTimeString([], {hour: 'numeric', minute: '2-digit'}))} · ends after 30 min idle</span>`
      : `<span>${ended ? e(endReasons[ended] || 'Session ended') : 'No session open'}</span>`;
    const actions = live
      ? '<button class="secondary" data-terminal-end>End session</button>'
      : `<button class="primary" data-terminal-open ${canOpen && !busy ? '' : 'disabled'}>${busy ? 'Opening…' : ended ? 'Open a new session' : 'Open terminal'}</button>`;
    const elsewhere = others.length ? `<p class="form-help">${others.length} other session${others.length === 1 ? '' : 's'} open on this machine: ${others.map(s => `${e(s.opened_by)}, started ${e(time(s.started))} <button class="link-button" data-terminal-end-other="${e(s.id)}">End</button>`).join('; ')}</p>` : '';
    return `<div class="terminal-bar">${left}${actions}</div>${elsewhere}`;
  }

  function logHtml() {
    const log = status?.log || [];
    if (!log.length) return '';
    return `<section class="inventory-table"><h3>Session log</h3><div class="table-scroll"><table><thead><tr><th scope="col">Opened by</th><th scope="col">Started</th><th scope="col">Length</th><th scope="col">How it ended</th></tr></thead><tbody>${log.map(s => `<tr><td>${e(s.opened_by)}</td><td>${e(time(s.started))}</td><td>${s.ended ? e(duration(s.ended - s.started)) : 'Open'}</td><td>${s.end_reason ? e(endReasons[s.end_reason] || s.end_reason) : '—'}</td></tr>`).join('')}</tbody></table></div></section>`;
  }

  const parts = now => ({
    bar: barHtml(now) + (actionError ? `<p class="error" role="alert">${e(actionError)}</p>` : ''),
    access: accessHtml(),
    log: logHtml(),
  });

  function html(node, now) {
    if (node.id !== nodeId) { leave(); nodeId = node.id; status = null; statusError = ''; refresh(); }
    const p = parts(now);
    return `<div class="terminal-panel" data-terminal-panel><div data-terminal-part="bar">${p.bar}</div><div data-terminal-slot class="terminal-slot"></div></div><div data-terminal-part="access">${p.access}</div><div data-terminal-part="log">${p.log}</div>`;
  }

  // Updates this tab's text without touching the terminal itself, so typing keeps its focus.
  function paint() {
    if (!document.querySelector('[data-terminal-panel]')) return;
    const p = parts(Math.floor(Date.now() / 1000));
    document.querySelectorAll('[data-terminal-part]').forEach(n => { n.innerHTML = p[n.dataset.terminalPart]; });
    bind();
  }

  function bind() {
    const slot = document.querySelector('[data-terminal-slot]');
    if (slot && host && host.parentElement !== slot) {
      const focused = host.contains(document.activeElement);
      slot.append(host);
      if (session) requestAnimationFrame(() => { resize(); if (focused) term.focus(); });
    }
    const open = document.querySelector('[data-terminal-open]');
    if (open) open.onclick = () => openSession();
    const end = document.querySelector('[data-terminal-end]');
    if (end) end.onclick = () => endSession(session);
    document.querySelectorAll('[data-terminal-end-other]').forEach(b => b.onclick = () => endSession(b.dataset.terminalEndOther));
    const signIn = document.querySelector('[data-terminal-signin]');
    if (signIn) signIn.onclick = async () => { await signInWithTailscale(); refresh(); };
    const limit = document.querySelector('[data-terminal-limit]');
    if (limit) limit.onchange = () => setLimit(limit.value);
  }

  // Leaving the node ends this page's session, so it does not wait out the idle limit.
  function leave() {
    if (session && !ended) api('terminal/end', {id: session}).catch(() => {});
    session = null; ended = null; actionError = ''; note = ''; nodeId = null; busy = false; request++; life++;
    if (term) term.reset();
  }

  return {html, bind, leave, refresh};
})();
