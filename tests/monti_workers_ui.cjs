// Monti workers on the Agents screen: turn a project on for pickup, add, pause, resume, edit and delete.
const {spawn}=require('node:child_process'),http=require('node:http');
const fs=require('node:fs'),net=require('node:net'),os=require('node:os'),path=require('node:path');
const browserType=require('playwright')[process.env.XENIA_TEST_BROWSER||'chromium'];
(async()=>{
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'xenia-monti-workers-ui-')),socket=net.createServer();
 await new Promise(r=>socket.listen(0,'127.0.0.1',r));const port=socket.address().port;await new Promise(r=>socket.close(r));
 // Monti with no ready work, so nothing is claimed while the screen is exercised.
 const calls=[];const monti=http.createServer((req,res)=>{calls.push([req.method,req.url,req.headers.authorization]);res.setHeader('Content-Type','application/json');res.end(req.url==='/api/v1/ready-work'?'[]':'{}');});
 await new Promise(r=>monti.listen(0,'127.0.0.1',r));
 const base=`http://127.0.0.1:${port}`,admin='synthetic-monti-workers-ui-admin-token';let browser,page;
 delete process.env.XENIA_MONTI_TOKEN;
 const server=spawn(path.resolve('target/debug/xenia'),['controller'],{env:{...process.env,XENIA_TOKEN:admin,XENIA_DB:path.join(root,'db'),XENIA_LISTEN:`127.0.0.1:${port}`,XENIA_MONTI_URL:`http://127.0.0.1:${monti.address().port}`}});
 async function api(route,body,token=admin){const r=await fetch(base+'/api/'+route,{method:body?'POST':'GET',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:body?JSON.stringify(body):undefined});if(!r.ok)throw Error(`${route}: ${r.status} ${await r.text()}`);return r.json()}
 let beat;
 try{
  let ready=false;for(let i=0;i<100;i++){try{await api('agents/list',{});ready=true;break}catch{}await new Promise(r=>setTimeout(r,50))}if(!ready)throw Error('Controller did not start');
  const worker=(await api('workers/enroll',{id:'mini'})).token;
  const heartbeat=()=>api('heartbeat',{id:'mini',name:'Mac mini',capacity:2,runners:['claude'],instance_id:'instance',agent_runtime:1},worker);
  await heartbeat();beat=setInterval(()=>heartbeat().catch(()=>{}),4000);
  const project=(await api('projects',{name:'xenia',repository:'xenia'})).id;
  browser=await browserType.launch({headless:true});page=await browser.newPage({serviceWorkers:'block',viewport:{width:Number(process.env.XENIA_TEST_WIDTH||320),height:900}});const errors=[];
  page.on('pageerror',e=>errors.push(e.message));page.on('console',m=>{if(m.type()==='error')errors.push(m.text())});
  page.on('dialog',d=>d.accept());
  await page.goto(base);
  await page.getByLabel('Controller token').fill(admin);await page.getByRole('button',{name:'Connect',exact:true}).click();
  await page.getByRole('button',{name:'Agents',exact:true}).click();
  await page.getByRole('heading',{name:'No Monti workers yet',exact:true}).waitFor();
  // Automatic pickup starts off for every project.
  const pickup=page.getByLabel('Pick up xenia tickets',{exact:true});
  if(await pickup.isChecked())throw Error('A project was turned on for automatic pickup by default');
  await pickup.check();
  for(let i=0;i<50&&!(await api('worker-agents')).projects[0].auto_pull;i++)await new Promise(r=>setTimeout(r,100));
  if(!(await api('worker-agents')).projects[0].auto_pull)throw Error('Turning on pickup was not saved');
  await page.getByLabel('Pick up xenia tickets',{exact:true}).waitFor();
  if(!(await page.getByLabel('Pick up xenia tickets',{exact:true}).isChecked()))throw Error('Pickup checkbox did not stay on');
  await page.getByText('Add a Monti worker',{exact:true}).click();
  const create=page.locator('form[data-aon-worker-create]');
  await create.getByLabel('Worker name',{exact:true}).fill('Mini <b>Claude</b>');
  await create.locator('select[name=node_id]').selectOption('mini');
  await create.getByLabel('Monti worker token',{exact:true}).fill('agent-token-1234');
  await create.getByLabel('Worker instructions',{exact:true}).fill('Keep changes small.');
  await create.getByRole('button',{name:'Add worker',exact:true}).click();
  await page.getByRole('heading',{name:'Mini <b>Claude</b>',exact:true}).waitFor();
  if(await page.locator('[data-agent-surface] b').count())throw Error('Worker name interpreted as HTML');
  await page.getByText('token …1234').waitFor();
  await page.getByText(/0 of 5 runs today/).waitFor();
  const id=(await api('worker-agents')).agents[0].id;
  // The controller polls Monti with this worker's token and says what it found.
  await page.getByText('No ready work',{exact:true}).waitFor({timeout:15000});
  if(process.env.XENIA_SCREENSHOT){const row=page.locator('[data-worker-row]');await row.scrollIntoViewIfNeeded();await page.locator('#content').screenshot({path:process.env.XENIA_SCREENSHOT});}
  if(!calls.some(c=>c[1]==='/api/v1/ready-work'&&c[2]==='Bearer agent-token-1234'))throw Error('Monti was not asked with the worker token: '+JSON.stringify(calls));
  await page.getByRole('button',{name:'Pause worker',exact:true}).click();
  await page.getByText('Paused by you',{exact:true}).waitFor();
  await page.getByRole('button',{name:'Resume worker',exact:true}).click();
  await page.getByRole('button',{name:'Pause worker',exact:true}).waitFor();
  await page.getByText('Edit worker',{exact:true}).click();
  const edit=page.locator(`form[data-aon-worker-edit="${id}"]`);
  await edit.getByLabel('Runs at once',{exact:true}).fill('2');
  await edit.getByLabel('Runs per day',{exact:true}).fill('3');
  await edit.getByRole('button',{name:'Save worker',exact:true}).click();
  await page.getByText(/up to 2 at once · 0 of 3 runs today/).waitFor();
  const saved=(await api('worker-agents')).agents[0];
  if(saved.token_hint!=='1234'||saved.instructions!=='Keep changes small.')throw Error('Edit changed the token or instructions: '+JSON.stringify(saved));
  await page.getByRole('button',{name:'Delete worker',exact:true}).click();
  await page.getByRole('heading',{name:'No Monti workers yet',exact:true}).waitFor();
  if(errors.length)throw Error(errors.join('\n'));
  console.log('Monti workers UI ok');
 }finally{clearInterval(beat);await browser?.close();server.kill();monti.close();fs.rmSync(root,{recursive:true,force:true});}
})().catch(error=>{console.error(error);process.exit(1);});
