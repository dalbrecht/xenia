// Real controller: open a node, read its reported inventory, link a checkout and request a rescan.
const {spawn}=require('node:child_process');
const fs=require('node:fs'),net=require('node:net'),os=require('node:os'),path=require('node:path');
const browserType=require('playwright')[process.env.XENIA_TEST_BROWSER||'chromium'];
(async()=>{
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'xenia-inventory-ui-')),sock=net.createServer();await new Promise(r=>sock.listen(0,'127.0.0.1',r));const port=sock.address().port;await new Promise(r=>sock.close(r));
 const base=`http://127.0.0.1:${port}`,admin='synthetic-inventory-ui-admin-token';
 const controller=spawn(path.resolve('target/debug/xenia'),['controller'],{env:{...process.env,XENIA_TOKEN:admin,XENIA_LISTEN:`127.0.0.1:${port}`,XENIA_DB:path.join(root,'db')}});let browser;
 async function api(route,body={},token=admin){const r=await fetch(base+'/api/'+route,{method:'POST',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:JSON.stringify(body)});if(!r.ok)throw Error(`${route}: ${r.status} ${await r.text()}`);return r.json()}
 try {
  let ready=false;for(let i=0;i<100;i++){try{await api('workspace');ready=true;break}catch{}await new Promise(r=>setTimeout(r,50))}if(!ready)throw Error('Controller failed to start');
  const worker=(await api('workers/enroll',{id:'mini'})).token;
  const inventory={version:1,hash:'aa11',projects_root:'/Users/w/projects',
   machine:{os:'macos',os_version:'macOS 26.1',arch:'aarch64',host_name:'mini',user:'buildrunner',cpu:{brand:'Apple M4 Pro',logical_cores:12},memory_total_bytes:24e9,disk_free_bytes:412e9,disk_total_bytes:1000e9},
   agents:[{name:'Claude Code',program:'claude',version:'2.4.1',path:'/Users/w/.local/bin'}],
   tools:[{name:'Rust',program:'rustc',version:'1.95.0',path:'/Users/w/.cargo/bin'},{name:'<img src=x onerror="window.injected=true">',program:'x',version:null,path:'/a/very/long/path/that/should/wrap/and/never/overflow/a/narrow/phone/screen/at/all'}],
   apps:[{name:'Xcode',version:'26.1'}],
   repositories:[{project:'monti',repository:'monti',remote:'https://github.com/dalbrecht/monti.git',branch:'main',changed_files:0,ahead:0,behind:3,usable:true},{project:'scratch',repository:'notes',remote:null,branch:'main',changed_files:2,ahead:null,behind:null,usable:true},{project:'loose',repository:'loose',remote:null,branch:'main',changed_files:null,ahead:null,behind:null,usable:false}]};
  const beat={id:'mini',name:'Mac mini',capacity:2,runners:['claude'],instance_id:'one'};
  const reply=await api('heartbeat',{...beat,inventory},worker);
  if(reply.inventory_hash!=='aa11')throw Error('Controller did not echo the inventory hash');
  await api('projects',{name:'monti',repository:'monti'});
  browser=await browserType.launch({headless:true});const width=Number(process.env.XENIA_TEST_WIDTH||320);const page=await browser.newPage({serviceWorkers:'block',viewport:{width,height:900}}),errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(base);await page.getByLabel('Controller token').fill(admin);await page.getByRole('button',{name:'Connect',exact:true}).click();await page.getByRole('button',{name:'Nodes',exact:false}).click();
  await page.getByRole('button',{name:'Open Mac mini'}).click();
  const detail=page.locator('[data-node-detail="mini"]');await detail.getByRole('heading',{name:'Mac mini'}).waitFor();
  await detail.getByRole('tab',{name:'Inventory'}).waitFor();
  for(const text of ['Apple M4 Pro · 12 cores','Claude Code 2.4.1','Xcode 26.1','1.95.0','2 uncommitted files','clean · 3 behind'])await detail.getByText(text,{exact:false}).first().waitFor();
  if(await page.locator('[data-node-detail] img').count()||await page.evaluate(()=>!!window.injected))throw Error('Reported names interpreted as HTML');
  if(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth))throw Error(`Inventory overflows at ${width}px`);
  const monti=detail.locator('tr').filter({hasText:'dalbrecht/monti'});await monti.getByText('Linked',{exact:true}).waitFor();
  if(process.env.XENIA_TEST_SCREENSHOT)await page.screenshot({path:process.env.XENIA_TEST_SCREENSHOT,fullPage:true});
  await detail.locator('tr').filter({hasText:'scratch'}).getByRole('button',{name:'Add as project'}).click();
  if(await page.locator('#projectform [name=name]').inputValue()!=='scratch'||await page.locator('#projectform [name=repository]').inputValue()!=='notes')throw Error('Add as project did not prefill the checkout');
  await page.locator('#project-dialog .close').first().click();
  const loose=detail.locator('tr').filter({hasText:'loose'});await loose.getByText('changes unknown').waitFor();await loose.getByText('Move it to loose/loose',{exact:false}).waitFor();
  if(await loose.getByRole('button',{name:'Add as project'}).count())throw Error('A checkout Xenia cannot run was offered as a project');
  await detail.getByRole('button',{name:'Rescan',exact:true}).click();await detail.getByRole('button',{name:'Rescan requested…'}).waitFor();
  const asked=await api('heartbeat',beat,worker);if(!asked.inventory_rescan)throw Error('Heartbeat did not carry the rescan request');
  // A cached report resent before the rescan finished does not end the request.
  await api('heartbeat',{...beat,inventory},worker);const still=await api('heartbeat',beat,worker);if(!still.inventory_rescan)throw Error('A cached report ended the rescan');
  await api('heartbeat',{...beat,inventory:{...inventory,hash:'bb22',rescan_answered:asked.inventory_rescan,apps:[{name:'Xcode',version:'26.2'}]}},worker);
  await detail.getByText('Xcode 26.2',{exact:true}).waitFor({timeout:12000});await detail.getByRole('button',{name:'Rescan',exact:true}).waitFor();
  await page.getByRole('button',{name:'Nodes'}).first().click();
  await detail.waitFor({state:'detached'});
  if(errors.length)throw Error(errors.join('\n'));
  console.log(`Node inventory, linked checkout, add as project and rescan at ${width}px: PASS`);
 } finally {await browser?.close();if(controller.exitCode===null){const exited=new Promise(r=>controller.once('exit',r));controller.kill();await exited;}fs.rmSync(root,{recursive:true,force:true})}
})().catch(e=>{console.error(e);process.exitCode=1});
