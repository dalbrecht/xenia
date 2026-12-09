// capture.command for `starboard capture` (starboard.yaml), and the comp renderer.
//
//   starboard capture --pass 001 workspace.node-inventory   # runs: node scripts/capture.cjs
//   node scripts/capture.cjs comps                            # render each comp board to the PNG beside it
//
// Capture starts a throwaway controller from target/debug/xenia with one demo machine and
// screenshots each shot of Starboard's plan. Gantry renders no HTML, so its fidelity gate
// compares a capture with the PNG beside each .dc.html board, rendered at web-wide size.
const {spawn}=require('node:child_process');
const fs=require('node:fs'),net=require('node:net'),os=require('node:os'),path=require('node:path');
const {chromium}=require('playwright');

const root=path.resolve(__dirname,'..');
const compsDir=path.join(root,'docs/design/comps/worker-presence');
// The board each comp'd screen is compared with, and how to open the screen from the Nodes list.
const screens={
 'workspace.node-inventory':{board:'NodeInventory.dc.html',tab:'Inventory'},
 'workspace.node-queues':{board:'NodeQueues.dc.html',tab:'Queues'},
 'workspace.node-terminal':{board:'NodeTerminal.dc.html',tab:'Terminal'},
};
const WEB_WIDE={width:1440,height:900};

async function renderComps(){
 const runtime=fs.readFileSync(path.join(__dirname,'comp-runtime.js'),'utf8');
 const browser=await chromium.launch();
 try {
  for(const {board} of Object.values(screens)){
   const page=await browser.newPage({viewport:WEB_WIDE,reducedMotion:'reduce'});
   await page.route('**/support.js',route=>route.fulfill({body:runtime,contentType:'text/javascript'}));
   await page.goto('file://'+path.join(compsDir,board));
   await page.waitForSelector('body[data-comp-ready]');
   await page.evaluate(()=>document.fonts.ready);await page.waitForTimeout(400);
   await page.screenshot({path:path.join(compsDir,board.replace(/\.html$/,'.png'))});
   await page.close();
  }
 } finally {await browser.close()}
 console.error(`comps: ${Object.keys(screens).length} boards rendered beside their .dc.html`);
}

/** Demo data shaped like the node comps: one Mac with an inventory and queues on two projects. */
async function seed(api){
 const monti=(await api('projects',{name:'monti',repository:'monti'})).id,xenia=(await api('projects',{name:'xenia',repository:'xenia'})).id;
 const token=(await api('workers/enroll',{id:'mini'})).token;
 const inventory={version:1,hash:'aa11',projects_root:'/Users/buildrunner/projects',
  machine:{os:'macos',os_version:'macOS 26.1',arch:'aarch64',host_name:'mini',user:'buildrunner',cpu:{brand:'Apple M4 Pro',logical_cores:12},memory_total_bytes:24e9,disk_free_bytes:412e9,disk_total_bytes:1000e9},
  agents:[{name:'Claude Code',program:'claude',version:'2.4.1',path:'/Users/buildrunner/.local/bin'},{name:'Codex',program:'codex',version:'0.71.0',path:'/opt/homebrew/bin'}],
  tools:[{name:'Rust',program:'rustc',version:'1.95.0',path:'/Users/buildrunner/.cargo/bin'},{name:'Node',program:'node',version:'22.12.0',path:'/opt/homebrew/bin'},{name:'Go',program:'go',version:'1.27.4',path:'/opt/homebrew/bin'}],
  apps:[{name:'Xcode',version:'26.1'}],
  repositories:[{project:'monti',repository:'monti',remote:'https://github.com/dalbrecht/monti.git',branch:'main',changed_files:0,ahead:0,behind:3,usable:true},{project:'xenia',repository:'xenia',remote:'https://github.com/dalbrecht/xenia.git',branch:'main',changed_files:2,ahead:1,behind:0,usable:true}]};
 const policy={project_checkout:false,setup_scripts:false,containers:false,runners:['claude','codex'],projects:['monti','xenia'],max_workers:4,platform:'macos'};
 await api('heartbeat',{id:'mini',name:'Mac mini',capacity:4,runners:['claude','codex'],instance_id:'one',policy,inventory},token);
 await api('eligibility',{id:'mini',instance_id:'one',eligible:[monti,xenia]},token);
}

async function capture(){
 const planFile=process.env.STARBOARD_CAPTURE_PLAN;
 if(!planFile)throw Error('run me through `starboard capture`: STARBOARD_CAPTURE_PLAN is not set');
 const plan=JSON.parse(fs.readFileSync(planFile,'utf8'));
 const binary=process.env.XENIA_BIN||path.join(root,'target/debug/xenia');
 if(!fs.existsSync(binary))throw Error(`No controller binary at ${binary}: run cargo build (or set XENIA_BIN)`);
 const data=fs.mkdtempSync(path.join(os.tmpdir(),'xenia-capture-')),sock=net.createServer();
 await new Promise(r=>sock.listen(0,'127.0.0.1',r));const port=sock.address().port;await new Promise(r=>sock.close(r));
 const base=`http://127.0.0.1:${port}`,admin='synthetic-capture-admin-token';
 // Why: inherit nothing XENIA_* from this shell, so demo data never reaches a configured real service.
 const env=Object.fromEntries(Object.entries(process.env).filter(([name])=>!name.startsWith('XENIA_')));
 const controller=spawn(binary,['controller'],{env:{...env,XENIA_TOKEN:admin,XENIA_LISTEN:`127.0.0.1:${port}`,XENIA_DB:path.join(data,'db')},stdio:['ignore','ignore','inherit']});
 const api=async(route,body={},token=admin)=>{const r=await fetch(`${base}/api/${route}`,{method:'POST',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:JSON.stringify(body)});if(!r.ok)throw Error(`${route}: ${r.status} ${await r.text()}`);return r.json()};
 let browser,failed=0;
 try {
  let ready=false;for(let i=0;i<200&&!ready;i++){try{await api('workspace');ready=true}catch{await new Promise(r=>setTimeout(r,50))}}
  if(!ready)throw Error('the controller did not start');
  await seed(api);
  browser=await chromium.launch();
  for(const shot of plan.shots){
   const screen=screens[shot.screen];
   if(!screen?.tab){console.error(`capture: no way to open ${shot.screen}; add it to scripts/capture.cjs`);failed++;continue}
   const context=await browser.newContext({serviceWorkers:'block',viewport:{width:shot.width,height:shot.height},colorScheme:plan.appearance==='dark'?'dark':'light',reducedMotion:'reduce'});
   const page=await context.newPage();
   try {
    await page.goto(base);await page.getByLabel('Controller token').fill(admin);await page.getByRole('button',{name:'Connect',exact:true}).click();
    await page.getByRole('button',{name:'Nodes',exact:false}).first().click();
    await page.getByRole('button',{name:'Open Mac mini'}).click();
    const detail=page.locator('[data-node-detail="mini"]');
    await detail.getByRole('tab',{name:screen.tab}).click();
    await page.waitForLoadState('networkidle');await page.evaluate(()=>document.fonts.ready);await page.waitForTimeout(300);
    const out=path.resolve(root,shot.file);fs.mkdirSync(path.dirname(out),{recursive:true});
    await page.screenshot({path:out});console.error(`capture: ${shot.file}`);
   } catch(e){console.error(`capture: ${shot.screen} at ${shot.formFactor}: ${e.message}`);failed++}
   finally {await context.close()}
  }
 } finally {
  await browser?.close();
  if(controller.exitCode===null){const exited=new Promise(r=>controller.once('exit',r));controller.kill();await exited}
  fs.rmSync(data,{recursive:true,force:true});
 }
 return failed;
}

(async()=>{
 if(process.argv[2]==='comps')return renderComps();
 if(await capture()>0)process.exitCode=1;
})().catch(e=>{console.error(e);process.exitCode=2});
