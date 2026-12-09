// Real controller, worker and shell: open a node's Terminal tab through Tailscale sign-in, type, end, read the log.
const {spawn}=require('node:child_process');
const fs=require('node:fs'),net=require('node:net'),os=require('node:os'),path=require('node:path');
const browserType=require('playwright')[process.env.XENIA_TEST_BROWSER||'chromium'];
(async()=>{
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'xenia-terminal-ui-')),sock=net.createServer();await new Promise(r=>sock.listen(0,'127.0.0.1',r));const port=sock.address().port;await new Promise(r=>sock.close(r));
 const base=`http://127.0.0.1:${port}`,admin='synthetic-terminal-ui-admin-token',login='tester@example.com';
 const clean=Object.fromEntries(Object.entries(process.env).filter(([k])=>!k.startsWith('XENIA_')||k.startsWith('XENIA_TEST_')));
 const binary=path.resolve(process.platform==='win32'?'target/debug/xenia.exe':'target/debug/xenia');
 const procs=[spawn(binary,['controller'],{env:{...clean,XENIA_TOKEN:admin,XENIA_LISTEN:`127.0.0.1:${port}`,XENIA_DB:path.join(root,'db'),XENIA_TAILSCALE_LOGINS:login}})];let browser;
 async function api(route,body={},token=admin){const r=await fetch(base+'/api/'+route,{method:'POST',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:JSON.stringify(body)});if(!r.ok)throw Error(`${route}: ${r.status} ${await r.text()}`);return r.json()}
 try {
  let ready=false;for(let i=0;i<100;i++){try{await api('workspace');ready=true;break}catch{}await new Promise(r=>setTimeout(r,50))}if(!ready)throw Error('Controller failed to start');
  const workerToken=(await api('workers/enroll',{id:'shell'})).token;fs.mkdirSync(path.join(root,'projects'));
  procs.push(spawn(binary,['worker'],{env:{...clean,XENIA_WORKER_HOME:path.join(root,'w'),XENIA_WORKER_TOKEN:workerToken,XENIA_WORKER_DB:path.join(root,'worker.db'),XENIA_STOP_FILE:path.join(root,'stop'),XENIA_CONTROLLER:base,XENIA_NODE_ID:'shell',XENIA_NODE_NAME:'Shell box',XENIA_PROJECTS_ROOT:path.join(root,'projects'),XENIA_ALLOW_TERMINAL:'1'}}));
  for(let i=0;i<200;i++){const nodes=(await api('workspace',{mode:'nodes'})).nodes;if(nodes.some(n=>n.id==='shell'&&n.last_seen>0))break;await new Promise(r=>setTimeout(r,100))}
  browser=await browserType.launch({headless:true});const width=Number(process.env.XENIA_TEST_WIDTH||1440);
  // As tailscale serve does: every request carries the signed-in Tailscale login.
  const context=await browser.newContext({serviceWorkers:'block',viewport:{width,height:900},extraHTTPHeaders:{'tailscale-user-login':login}});
  const page=await context.newPage(),errors=[];page.on('pageerror',e=>errors.push(e.message));
  // The page holds a credential that opens shells: it runs only its own scripts and no site may frame it.
  page.on('console',m=>{if(/Content.Security.Policy/i.test(m.text()))errors.push(m.text())});
  const policy=(await page.goto(base)).headers()['content-security-policy']||'';
  if(!policy.includes("script-src 'self'")||!policy.includes("frame-ancestors 'none'"))throw Error(`Page policy missing: ${policy}`);
  await page.getByText('Connected',{exact:true}).waitFor();
  await page.getByRole('button',{name:'Nodes',exact:false}).click();
  await page.getByRole('button',{name:'Open Shell box'}).click();
  const detail=page.locator('[data-node-detail="shell"]');await detail.getByRole('tab',{name:'Terminal'}).click();
  await detail.getByText(`you came through Tailscale as ${login}`,{exact:false}).waitFor();
  await detail.getByRole('button',{name:'Open terminal'}).click();
  await detail.getByRole('button',{name:'End session'}).waitFor();
  await detail.locator('.xterm-screen').click();
  await page.keyboard.type(process.platform==='win32'?'echo ("xenia-" + (40+2))':'echo "xenia-$((40+2))"');await page.keyboard.press('Enter');
  await page.waitForFunction(()=>document.querySelector('.xterm-rows')?.textContent.includes('xenia-42'),null,{timeout:30000});
  // A background re-render keeps the session and the typed focus.
  await page.evaluate(()=>render());
  if(!(await detail.locator('.xterm-rows').textContent()).includes('xenia-42'))throw Error('A re-render reset the terminal');
  if(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth))throw Error(`Terminal overflows at ${width}px`);
  if(process.env.XENIA_TEST_SCREENSHOT)await page.screenshot({path:process.env.XENIA_TEST_SCREENSHOT,fullPage:true});
  await detail.getByRole('button',{name:'End session'}).click();
  await detail.getByRole('button',{name:'Open a new session'}).waitFor();
  await detail.getByRole('cell',{name:'Ended in the browser'}).waitFor();
  // The sign-in limit select saves.
  await detail.getByLabel('Terminal sign-in limit').selectOption('86400');
  await detail.getByText('Terminal sign-in limit set to 1 day.').waitFor();
  if((await api('terminal/status',{node_id:'shell'})).sign_in_limit!==86400)throw Error('Sign-in limit not saved');
  // Leaving the node while an open is in flight ends that session rather than attaching it to the next node.
  let release;const held=new Promise(r=>release=r);
  await page.route('**/api/terminal/open',async route=>{await held;await route.continue()});
  await detail.getByRole('button',{name:'Open a new session'}).click();
  const opened=page.waitForResponse(r=>r.url().endsWith('/api/terminal/open'));
  await page.evaluate(()=>TerminalUI.leave());release();await opened;
  const stillOpen=async()=>(await api('terminal/status',{node_id:'shell'})).open.length;
  for(let i=0;i<100&&await stillOpen();i++)await new Promise(r=>setTimeout(r,100));
  if(await stillOpen())throw Error('A session that opened after leaving the node was left running');
  if(errors.length)throw Error(errors.join('\n'));
  console.log(`Node terminal: Tailscale sign-in, open, type, re-render, end, log, sign-in limit and leaving mid-open at ${width}px: PASS`);
 } finally {
  await browser?.close();fs.writeFileSync(path.join(root,'stop'),'');
  for(const p of procs.slice(1).reverse()){if(p.exitCode===null){const exited=new Promise(r=>p.once('exit',r));setTimeout(()=>p.kill(),30000).unref();await exited;}}
  if(procs[0].exitCode===null){const exited=new Promise(r=>procs[0].once('exit',r));procs[0].kill();await exited;}
  fs.rmSync(root,{recursive:true,force:true});
 }
})().catch(e=>{console.error(e);process.exitCode=1});
