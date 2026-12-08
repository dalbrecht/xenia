// Learned skills: review proposals in Attention, then copy and retire approved skills on Agents.
const {spawn}=require('node:child_process');
const fs=require('node:fs'),net=require('node:net'),os=require('node:os'),path=require('node:path'),crypto=require('node:crypto');
const browserType=require('playwright')[process.env.XENIA_TEST_BROWSER||'chromium'];
(async()=>{
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'xenia-skills-ui-')),socket=net.createServer();
 await new Promise(r=>socket.listen(0,'127.0.0.1',r));const port=socket.address().port;await new Promise(r=>socket.close(r));
 const base=`http://127.0.0.1:${port}`,admin='synthetic-skills-ui-admin-token';let browser;
 const server=spawn(path.resolve('target/debug/xenia'),['controller'],{env:{...process.env,XENIA_TOKEN:admin,XENIA_DB:path.join(root,'db'),XENIA_LISTEN:`127.0.0.1:${port}`}});
 async function api(route,body,token=admin){const r=await fetch(base+'/api/'+route,{method:body?'POST':'GET',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:body?JSON.stringify(body):undefined});if(!r.ok)throw Error(`${route}: ${r.status} ${await r.text()}`);return r.json()}
 try{
  let ready=false;for(let i=0;i<100;i++){try{await api('state');ready=true;break}catch{}await new Promise(r=>setTimeout(r,50))}if(!ready)throw Error('Controller did not start');
  const worker=(await api('workers/enroll',{id:'mini'})).token;
  await api('heartbeat',{id:'mini',name:'Mac mini',capacity:2,runners:['claude'],instance_id:'instance'},worker);
  const project=(await api('projects',{name:'monti',repository:'monti'})).id;
  // A run that finished on the worker and proposed skills, as the worker reports them.
  async function finishedRun(prompt,proposals){
   const job=(await api('jobs',{project_id:project,runner:'claude',prompt})).id;
   const claimed=await api('claim',{id:'mini',instance_id:'instance',eligible:[project],claim_id:crypto.randomUUID()},worker);
   if(claimed.id!==job||!Array.isArray(claimed.skills))throw Error('Claim did not carry skills: '+JSON.stringify(claimed));
   await api('report',{id:job,node_id:'mini',state:'succeeded'},worker);
   await api('skills/report',{id:job,node_id:'mini',proposals},worker);
  }
  await finishedRun('Fix the release build',[{name:'release-build',description:'Use when a <b>release</b> build fails',body:'## Procedure\n1. npm ci\n2. cargo build --release',reason:'The web assets must be built first'}]);
  browser=await browserType.launch({headless:true});const page=await browser.newPage({serviceWorkers:'block',viewport:{width:Number(process.env.XENIA_TEST_WIDTH||320),height:900}});const errors=[];
  page.on('pageerror',e=>errors.push(e.message));page.on('console',m=>{if(m.type()==='error')errors.push(m.text())});
  page.on('dialog',d=>d.accept());
  await page.goto(base);
  await page.getByLabel('Controller token').fill(admin);await page.getByRole('button',{name:'Connect',exact:true}).click();
  await page.getByRole('button',{name:'Attention',exact:true}).click();
  await page.getByRole('heading',{name:'Skills to review',exact:true}).waitFor();
  const card=page.locator('[data-skill-proposal]');
  await card.getByRole('heading',{name:'release-build',exact:true}).waitFor();
  await card.getByText('New skill · monti').waitFor();
  await card.getByText('Why: The web assets must be built first').waitFor();
  await card.getByText(/From a Claude Code run on mini: Fix the release build/).waitFor();
  if(await page.locator('[data-agent-surface] b').count())throw Error('Skill description interpreted as HTML');
  if(process.env.XENIA_SCREENSHOT)await page.locator('#content').screenshot({path:process.env.XENIA_SCREENSHOT});
  // Edit before approving: the approved text is what runs get.
  await card.getByText('Review and edit',{exact:true}).click();
  const edit=card.locator('form[data-aon-skill-decide]');
  await edit.locator('textarea[name=body]').fill('## Procedure\n1. npm ci\n2. cargo build --release --locked');
  await edit.getByRole('button',{name:'Approve edited skill',exact:true}).click();
  await page.getByRole('heading',{name:'Skills to review',exact:true}).waitFor({state:'detached'});
  const [skill]=(await api('skills')).skills;
  if(skill.version!==1||!skill.body.endsWith('--locked'))throw Error('Approval did not keep the edit: '+JSON.stringify(skill));
  // A second proposal is rejected with one tap.
  await finishedRun('Tidy lint',[{name:'lint-fix',description:'Use when lint fails',body:'Run fmt'}]);
  await page.getByRole('heading',{name:'lint-fix',exact:true}).waitFor({timeout:15000});
  await page.locator('[data-skill-proposal]').getByRole('button',{name:'Reject',exact:true}).click();
  await page.getByRole('heading',{name:'Skills to review',exact:true}).waitFor({state:'detached'});
  if((await api('skills')).skills.length!==1)throw Error('A rejected proposal became a skill');
  await page.getByRole('button',{name:'Agents',exact:true}).click();
  await page.getByRole('heading',{name:'Learned skills',exact:true}).waitFor();
  const row=page.locator('[data-skill-row]');
  await row.getByText('Version 1 · monti · used in 1 run').waitFor();
  await row.getByRole('button',{name:'Copy to repo',exact:true}).click();
  const compose=page.locator('#compose');await compose.waitFor({state:'visible'});
  const prompt=await compose.getByLabel('What would you like to work on?').inputValue();
  if(!prompt.includes('.claude/skills/release-build/SKILL.md')||!prompt.includes('--locked'))throw Error('Copy to repo prompt: '+prompt);
  if(await compose.locator('select[name=project_id]').inputValue()!==project)throw Error('Copy to repo did not select the project');
  await compose.getByRole('button',{name:'Cancel',exact:true}).click();
  await row.getByRole('button',{name:'Retire skill',exact:true}).click();
  await page.getByRole('heading',{name:'No learned skills yet',exact:true}).waitFor();
  if(errors.length)throw Error(errors.join('\n'));
  console.log('Learned skills UI ok');
 }finally{await browser?.close();server.kill();fs.rmSync(root,{recursive:true,force:true});}
})().catch(error=>{console.error(error);process.exit(1);});
