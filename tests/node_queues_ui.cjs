// Real controller: set one queue, a project on every machine and everything at once from a node's Queues tab.
const {spawn}=require('node:child_process');
const fs=require('node:fs'),net=require('node:net'),os=require('node:os'),path=require('node:path');
const browserType=require('playwright')[process.env.XENIA_TEST_BROWSER||'chromium'];
(async()=>{
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'xenia-queues-ui-')),sock=net.createServer();await new Promise(r=>sock.listen(0,'127.0.0.1',r));const port=sock.address().port;await new Promise(r=>sock.close(r));
 const base=`http://127.0.0.1:${port}`,admin='synthetic-queues-ui-admin-token';
 const controller=spawn(path.resolve('target/debug/xenia'),['controller'],{env:{...process.env,XENIA_TOKEN:admin,XENIA_LISTEN:`127.0.0.1:${port}`,XENIA_DB:path.join(root,'db')}});let browser;
 async function api(route,body={},token=admin){const r=await fetch(base+'/api/'+route,{method:'POST',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:JSON.stringify(body)});if(!r.ok)throw Error(`${route}: ${r.status} ${await r.text()}`);return r.json()}
 try {
  let ready=false;for(let i=0;i<100;i++){try{await api('workspace');ready=true;break}catch{}await new Promise(r=>setTimeout(r,50))}if(!ready)throw Error('Controller failed to start');
  const monti=(await api('projects',{name:'monti',repository:'monti'})).id,xenia=(await api('projects',{name:'xenia',repository:'xenia'})).id,secret=(await api('projects',{name:'secret',repository:'secret'})).id;
  const policy=projects=>({project_checkout:false,setup_scripts:false,containers:false,runners:['claude'],projects,max_workers:4,platform:'macos'});
  async function machine(id,name,projects,eligible){const token=(await api('workers/enroll',{id})).token;await api('heartbeat',{id,name,capacity:2,runners:['claude'],instance_id:'one',policy:policy(projects)},token);await api('eligibility',{id,instance_id:'one',eligible},token)}
  await machine('mini','Mac mini',['monti','xenia'],[monti,xenia]);
  await machine('book','<b>MacBook</b>',[],[monti]);
  browser=await browserType.launch({headless:true});const width=Number(process.env.XENIA_TEST_WIDTH||320);const page=await browser.newPage({serviceWorkers:'block',viewport:{width,height:900}}),errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(base);await page.getByLabel('Controller token').fill(admin);await page.getByRole('button',{name:'Connect',exact:true}).click();await page.getByRole('button',{name:'Nodes',exact:false}).click();
  await page.getByRole('button',{name:'Open Mac mini'}).click();
  const detail=page.locator('[data-node-detail="mini"]');await detail.getByRole('tab',{name:'Queues'}).click();
  await detail.getByRole('heading',{name:'Queues on this node'}).waitFor();
  const cell=async(node,project)=>(await api('nodes/queues')).cells.find(c=>c.node_id===node&&c.project_id===project);
  // One cell from the node's own table.
  await detail.getByLabel('monti queue').selectOption('off');
  await detail.getByText('Set 1 queue.').waitFor();
  if((await cell('mini',monti)).mode!=='off')throw Error('Single queue was not saved');
  await detail.locator('tr').filter({hasText:'monti'}).first().getByText('Controller',{exact:false}).waitFor();
  const blocked=detail.locator('tbody tr').filter({hasText:'secret'}).first();await blocked.getByText('Blocked on the machine').waitFor();await blocked.getByText('Allow it on the machine first').waitFor();
  // The machine name is text, never markup.
  if(await detail.locator('th b').count())throw Error('Machine name interpreted as HTML');
  await detail.getByRole('columnheader',{name:'<b>MacBook</b>'}).waitFor();
  // A whole project on every machine.
  await detail.getByLabel('monti on every machine').selectOption('auto');
  await detail.locator('[data-queue-apply-row]').first().click();
  await detail.getByText('Set 2 queues.').waitFor();
  if((await cell('book',monti)).mode!=='auto'||(await cell('mini',monti)).mode!=='auto')throw Error('Project-wide apply missed a machine');
  // Everything at once skips what a machine blocks or has not checked out.
  await detail.getByLabel('Every queue on every machine').selectOption('on');
  // A background render before Apply keeps the choice.
  await page.evaluate(()=>render());if(await detail.getByLabel('Every queue on every machine').inputValue()!=='on')throw Error('A refresh reset the bulk selection');
  await detail.getByRole('button',{name:'Apply to all'}).click();
  await detail.getByText('Set 3 queues. Skipped 3',{exact:false}).waitFor();
  if((await cell('mini',xenia)).mode!=='on'||(await cell('mini',secret)).state!=='blocked')throw Error('Apply to all did not respect the machine');
  // Runs at a time stays within the machine maximum.
  await detail.getByRole('button',{name:'More runs at a time'}).click();
  await page.waitForFunction(()=>document.querySelector('.queue-stepper strong')?.textContent==='3');
  if(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth))throw Error(`Queues overflow at ${width}px`);
  if(process.env.XENIA_TEST_SCREENSHOT)await page.screenshot({path:process.env.XENIA_TEST_SCREENSHOT,fullPage:true});
  await detail.getByRole('tab',{name:'Inventory'}).click();await detail.getByRole('button',{name:'Rescan'}).waitFor();
  if(errors.length)throw Error(errors.join('\n'));
  console.log(`Node queues: one cell, a project on every machine, all at once and runs at a time at ${width}px: PASS`);
 } finally {await browser?.close();if(controller.exitCode===null){const exited=new Promise(r=>controller.once('exit',r));controller.kill();await exited;}fs.rmSync(root,{recursive:true,force:true})}
})().catch(e=>{console.error(e);process.exitCode=1});
