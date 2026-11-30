// Agent creation, durable waiting, attention, schedules, memory and credential UI.
const {spawn}=require('node:child_process'),{randomUUID}=require('node:crypto');
const fs=require('node:fs'),net=require('node:net'),os=require('node:os'),path=require('node:path');
const browserType=require('playwright')[process.env.XENIA_TEST_BROWSER||'chromium'];
(async()=>{
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'xenia-agents-ui-')),socket=net.createServer();
 await new Promise(r=>socket.listen(0,'127.0.0.1',r));const port=socket.address().port;await new Promise(r=>socket.close(r));
 const base=`http://127.0.0.1:${port}`,admin='synthetic-agents-ui-admin-token';let browser,page;
 const server=spawn(path.resolve('target/debug/xenia'),['controller'],{env:{...process.env,XENIA_TOKEN:admin,XENIA_DB:path.join(root,'db'),XENIA_LISTEN:`127.0.0.1:${port}`}});
 async function api(route,body={},token=admin){const r=await fetch(base+'/api/'+route,{method:'POST',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:JSON.stringify(body)});if(!r.ok)throw Error(`${route}: ${r.status} ${await r.text()}`);return r.json()}
 try{
  let ready=false;for(let i=0;i<100;i++){try{await api('agents/list');ready=true;break}catch{}await new Promise(r=>setTimeout(r,50))}if(!ready)throw Error('Controller did not start');
  const project=(await api('projects',{name:'example',repository:'repo'})).id;
  const worker=(await api('workers/enroll',{id:'node'})).token;
  await api('heartbeat',{id:'node',name:'Fixture',capacity:1,runners:['codex'],instance_id:'instance',agent_runtime:1},worker);
  browser=await browserType.launch({headless:true});page=await browser.newPage({serviceWorkers:'block',viewport:{width:Number(process.env.XENIA_TEST_WIDTH||320),height:900}}),errors=[];
  page.on('pageerror',e=>errors.push(e.message));page.on('console',m=>{if(m.type()==='error')errors.push(m.text())});
  await page.goto(base);if(await page.title()!=='Xenia')throw Error('Wrong page');
  async function mutate(route,name){const response=page.waitForResponse(r=>r.url().endsWith('/api/agents/'+route));await page.getByRole('button',{name,exact:true}).click();const reply=await response;if(!reply.ok())throw Error(await reply.text());await page.waitForFunction(()=>!AgentUI.editing()&&!deferredRender);}
  async function openSection(name){const summary=page.getByText(name,{exact:true});if(!await summary.evaluate(e=>e.closest('details').open))await summary.click();}

  await page.getByLabel('Controller token').fill(admin);await page.getByRole('button',{name:'Connect',exact:true}).click();
  await page.getByRole('button',{name:'Agents',exact:true}).click();
  await page.getByRole('button',{name:'Create agent',exact:true}).click();
  const form=page.locator('#agent-dialog form');
  await form.getByLabel('Name',{exact:true}).fill('Watcher <img src=x onerror=alert(1)>');
  await form.getByLabel('Standing instructions',{exact:true}).fill('Check CI using timers, save progress and ask before proceeding.');
  await form.getByRole('button',{name:'Create agent',exact:true}).click();
  await page.getByRole('heading',{name:'Watcher <img src=x onerror=alert(1)>',exact:true}).waitFor();
  if(await page.locator('[data-agent-surface] img').count())throw Error('Agent name interpreted as HTML');
  const agent=(await api('agents/list')).agents[0];
  await page.getByRole('button',{name:'Pause agent',exact:true}).click();await page.getByRole('button',{name:'Resume agent',exact:true}).waitFor();
  await openSection('Instructions and coordination policy');
  await page.getByLabel('min wake seconds',{exact:true}).fill('1');
  await mutate('update','Save instructions and policy');
  await page.getByLabel('Task objective',{exact:true}).fill('Watch fixture CI');
  await mutate('task','Start task');
  await page.getByRole('heading',{name:'Watch fixture CI',exact:true}).waitFor();
  await openSection('Timers and schedules');
  const date=new Date(Date.now()+3600000);const local=new Date(date-date.getTimezoneOffset()*60000).toISOString().slice(0,16);
  await page.getByLabel('Due time',{exact:true}).fill(local);
  await mutate('timer','Schedule');
  await openSection('Timers and schedules');
  await page.getByRole('button',{name:'Pause timer',exact:true}).click();
  await openSection('Progress and memory');
  await page.getByLabel('Memory text',{exact:true}).fill('Waiting for CI fixture');
  await mutate('memory','Save memory');
  await page.getByRole('button',{name:'Resume agent',exact:true}).click();
  const task=(await api('agents/tasks',{agent_id:agent.id}))[0];
  let claimed;for(let i=0;i<100;i++){claimed=await api('claim',{id:'node',instance_id:'instance',eligible:[project],claim_id:randomUUID()},worker);if(claimed)break;await new Promise(r=>setTimeout(r,100))}if(!claimed)throw Error('Task was not dispatched');
  await api('agent-tool',{action:'wait',request_id:'question',kind:'question',details:{question:'Which CI failure should I investigate?'}},claimed.agent.token);
  await api('report',{id:claimed.id,node_id:'node',state:'succeeded',session_id:'fixture-session',worktree:'/tmp/xenia-ui-fixture',branch:'fixture',event_id:randomUUID()},worker);
  await page.getByRole('button',{name:'Attention',exact:true}).click();
  await page.getByText(/Which CI failure should I investigate/).waitFor({timeout:12000});
  await page.getByRole('button',{name:'Open task',exact:true}).click();
  await page.getByLabel('Your answer',{exact:true}).fill('Investigate the unit test failure');
  await page.getByRole('button',{name:'Send answer',exact:true}).click();
  await page.getByRole('heading',{name:'question · answered',exact:true}).waitFor();
  await openSection('Event sources');
  await page.getByLabel('Source name',{exact:true}).fill('Fixture CI');
  await mutate('source','Create source credential');
  const secret=page.getByLabel('Copy credential now',{exact:true});await secret.waitFor();if((await secret.inputValue()).length<32)throw Error('Source credential not visible for copying');
  if(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth))throw Error('Agent layout overflows');
  if(errors.length)throw Error(errors.join('\n'));
  if(process.env.XENIA_TEST_SCREENSHOT)await page.screenshot({path:process.env.XENIA_TEST_SCREENSHOT,fullPage:false});
  await page.getByRole('button',{name:'Sign out',exact:true}).click();
  if(await page.locator('[data-agent-surface]').count())throw Error('Agent state remained after sign-out');
  console.log(`Agent creation/pause, policy, task, timer, memory, attention answer, one-time source credential, escaping, console health and sign-out at ${page.viewportSize().width}px: PASS`);
 }catch(error){if(page)console.error('UI diagnostic:',await page.locator('#notice').innerText(),await page.locator('#content').innerText());throw error;}finally{await browser?.close();if(server.exitCode===null){const exited=new Promise(r=>server.once('exit',r));server.kill();await exited;}fs.rmSync(root,{recursive:true,force:true})}
})().catch(e=>{console.error(e);process.exitCode=1});
