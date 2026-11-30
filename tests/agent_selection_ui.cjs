// Regressions for delayed task selection and pagination across agent ownership.
const assert=require('node:assert/strict'),{spawn}=require('node:child_process');
const {randomUUID}=require('node:crypto'),fs=require('node:fs'),net=require('node:net'),os=require('node:os'),path=require('node:path');
const browserType=require('playwright')[process.env.XENIA_TEST_BROWSER||'chromium'];
(async()=>{
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'xenia-selection-')),socket=net.createServer();
 await new Promise(r=>socket.listen(0,'127.0.0.1',r));const port=socket.address().port;await new Promise(r=>socket.close(r));
 const base=`http://127.0.0.1:${port}`,admin='synthetic-selection-admin-token';let browser;
 const server=spawn(path.resolve('target/debug/xenia'),['controller'],{env:{...process.env,XENIA_TOKEN:admin,XENIA_DB:path.join(root,'db'),XENIA_LISTEN:`127.0.0.1:${port}`}});
 async function api(route,body={}){const r=await fetch(base+'/api/'+route,{method:'POST',headers:{Authorization:'Bearer '+admin,'Content-Type':'application/json'},body:JSON.stringify(body)});if(!r.ok)throw Error(`${route}: ${r.status} ${await r.text()}`);return r.json()}
 try{
  for(let i=0;i<100;i++){try{await api('agents/list');break}catch{}await new Promise(r=>setTimeout(r,50))}
  const project=(await api('projects',{name:'example',repository:'repo'})).id;
  async function agent(name){const id=(await api('agents/create',{project_id:project,name,runner:'codex',instructions:'Wait for operator events'})).id;await api('agents/pause',{id,paused:true});return id}
  async function task(agent_id,objective){return (await api('agents/task',{agent_id,objective,request_id:randomUUID()})).id}
  const older=await agent('Older agent'),newer=await agent('Newer agent'),tasks=[];
  for(let n=1;n<=26;n++)tasks.push(await task(newer,`Task ${n}`));
  const otherTask=await task(older,'Other agent latest task');
  for(let n=0;n<24;n++)await agent(`Filler ${n}`);
  browser=await browserType.launch({headless:true});const page=await browser.newPage({serviceWorkers:'block',viewport:{width:Number(process.env.XENIA_TEST_WIDTH||320),height:900}}),errors=[];
  page.on('pageerror',e=>errors.push(e.message));
  await page.goto(base);await page.getByLabel('Controller token').fill(admin);await page.getByRole('button',{name:'Connect',exact:true}).click();
  await page.getByRole('button',{name:'Agents',exact:true}).click();await page.locator(`[data-agent="${newer}"]`).click();await page.getByRole('heading',{name:'Newer agent',exact:true}).waitFor();
  const a=tasks[25],b=tasks[24];
  async function openSection(name){const el=page.getByText(name,{exact:true});if(!await el.evaluate(e=>e.closest('details').open))await el.click()}
  async function submitDisplayedTask(route,fill,button){
   await page.locator(`[data-task="${a}"]`).click();await page.getByRole('heading',{name:'Task 26',exact:true}).waitFor();await fill();
   let release,started;const gate=new Promise(r=>release=r),held=new Promise(r=>started=r);
   const delay=async route=>{if(route.request().postDataJSON()?.id===b){started();await gate;}await route.continue()};
   await page.route('**/api/agents/detail',delay);
   let payload;
   try{
    await page.locator(`[data-task="${b}"]`).click();await held;
    await page.getByRole('heading',{name:'Task 26',exact:true}).waitFor();
    const pending=page.waitForRequest(r=>r.url().endsWith('/api/agents/'+route));
    await page.getByRole('button',{name:button,exact:true}).click();const request=await pending;payload=request.postDataJSON();
    assert.equal((await request.response()).status(),200);
   }finally{release();await page.unrouteAll({behavior:'wait'});}
   await page.getByRole('heading',{name:'Task 25',exact:true}).waitFor();await page.waitForFunction(()=>!AgentUI.editing());
   assert.equal(payload.task_id,a,`${route} was sent to the newly selected task instead of the displayed task`);
  }
  await submitDisplayedTask('event',()=>page.getByLabel('Task message',{exact:true}).fill('Message intended for task 26'),'Add to inbox');
  await submitDisplayedTask('memory',async()=>{await openSection('Progress and memory');await page.getByLabel('Memory text',{exact:true}).fill('Progress for task 26')},'Save memory');
  await submitDisplayedTask('timer',async()=>{await openSection('Timers and schedules');const date=new Date(Date.now()+3600000);await page.getByLabel('Due time',{exact:true}).fill(new Date(date-date.getTimezoneOffset()*60000).toISOString().slice(0,16))},'Schedule');
  const detail=await api('agents/detail',{id:a}),other=await api('agents/detail',{id:b});
  assert(detail.events.some(e=>e.payload.includes('Message intended for task 26')));assert.equal(detail.memory[0].body,'Progress for task 26');assert.equal(detail.timers.length,1);
  assert(!other.events.some(e=>e.payload.includes('Message intended for task 26')));assert.equal(other.memory.length,0);assert.equal(other.timers.length,0);
  console.log('Messages, memory and timers remain bound to the displayed task during delayed selection: PASS');
  await page.locator('[data-aon-page="tasks:older"]').click();await page.locator(`[data-task="${tasks[0]}"]`).waitFor();
  const requested=page.waitForRequest(r=>r.url().endsWith('/api/agents/tasks')&&r.postDataJSON()?.agent_id===older);
  await page.locator('[data-aon-page="agents:older"]').click();const request=await requested;
  await page.getByRole('heading',{name:'Older agent',exact:true}).waitFor();
  assert.equal(request.postDataJSON().before,null);await page.locator(`[data-task="${otherTask}"]`).waitFor();
  assert(await page.locator('[data-aon-page="tasks:newer"]').isDisabled());
  if(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth))throw Error('Selection UI overflows');
  assert.deepEqual(errors,[]);console.log('Agent paging resets task cursors and shows the new owner’s newest tasks: PASS');
 }finally{await browser?.close();if(server.exitCode===null){const exited=new Promise(r=>server.once('exit',r));server.kill();await exited;}fs.rmSync(root,{recursive:true,force:true})}
})().catch(e=>{console.error(e);process.exitCode=1});
