// Browser test: Tailscale sign-in with no typing, and the reason plus retry when it is refused.
// The Tailscale-User-Login header stands in for tailscale serve, which connects over loopback.
const browserType = require('playwright')[process.env.XENIA_TEST_BROWSER || 'chromium'];
const {spawn} = require('node:child_process');
const fs = require('node:fs'), net = require('node:net'), os = require('node:os'), path = require('node:path');
(async () => {
  const root=fs.mkdtempSync(path.join(os.tmpdir(),'xenia-tailscale-'));
  const socket=net.createServer(); await new Promise(resolve=>socket.listen(0,'127.0.0.1',resolve));
  const port=socket.address().port; await new Promise(resolve=>socket.close(resolve));
  const base=`http://127.0.0.1:${port}`, token='synthetic-tailscale-controller-token';
  const server=spawn(path.resolve('target/debug/xenia'),['controller'],{env:{...process.env,XENIA_TOKEN:token,XENIA_LISTEN:`127.0.0.1:${port}`,XENIA_DB:path.join(root,'db'),XENIA_TAILSCALE_LOGINS:'don@example.com'}});
  let browser;
  const api=async(route,body)=>{const r=await fetch(`${base}/api/${route}`,{method:body?'POST':'GET',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:body?JSON.stringify(body):undefined}); if(!r.ok)throw Error(`${route}: ${r.status}`);return r.json()};
  try {
    let connected=false; for(let i=0;i<100;i++){try{await api('state');connected=true;break}catch{await new Promise(resolve=>setTimeout(resolve,50))}} if(!connected)throw Error('Controller did not start');
    await api('projects',{name:'example',repository:'repo'});
    browser=await browserType.launch({headless:true,executablePath:process.env.XENIA_TEST_BROWSER==='webkit'?undefined:process.env.XENIA_CHROMIUM_BIN||undefined});
    const width=Number(process.env.XENIA_TEST_WIDTH||390), errors=[];
    const tailnet=await browser.newContext({serviceWorkers:'block',viewport:{width,height:844},extraHTTPHeaders:{'Tailscale-User-Login':'Don@Example.com'}});
    const page=await tailnet.newPage(); page.on('pageerror',e=>errors.push(e.message));
    await page.goto(base);
    await page.getByRole('button',{name:'Projects',exact:false}).click(); await page.getByText('example',{exact:true}).waitFor();
    if(await page.locator('#auth').evaluate(dialog=>dialog.open))throw Error('Sign-in dialog shown on the tailnet');
    if(!await page.evaluate(()=>localStorage.getItem('xenia-device-token')))throw Error('No device credential stored');

    const outside=await browser.newContext({serviceWorkers:'block',viewport:{width,height:844}});
    const other=await outside.newPage(); other.on('pageerror',e=>errors.push(e.message));
    await other.goto(base);
    await other.getByText(/did not reach Xenia through Tailscale/).waitFor();
    await other.getByRole('button',{name:'Sign in with Tailscale'}).waitFor();
    if(!await other.getByLabel('Controller token').isVisible())throw Error('Token field hidden after refusal');
    if(process.env.XENIA_TAILSCALE_SCREENSHOT)await other.screenshot({path:process.env.XENIA_TAILSCALE_SCREENSHOT});
    await outside.setExtraHTTPHeaders({'Tailscale-User-Login':'don@example.com'});
    await other.getByRole('button',{name:'Sign in with Tailscale'}).click();
    await other.getByRole('button',{name:'Projects',exact:false}).click(); await other.getByText('example',{exact:true}).waitFor();
    const devices=await api('pairing/devices',{});
    if(devices.length!==2)throw Error(`Expected 2 device credentials, got ${devices.length}`);
    if(errors.length)throw Error(errors.join('; '));
    console.log(`Tailscale sign-in at ${width} pixels: PASS`);
  } finally {if(browser)await browser.close();if(server.exitCode===null&&server.signalCode===null){server.kill();await new Promise(resolve=>server.once('exit',resolve))}fs.rmSync(root,{recursive:true,force:true})}
})().catch(e=>{console.error(e);process.exitCode=1});
