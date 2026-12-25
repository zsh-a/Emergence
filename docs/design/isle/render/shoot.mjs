// 渲染设计稿里的岛景。在本目录运行：
// npm install --no-save three@0.170.0 playwright-core && node shoot.mjs jobs.json
import {chromium} from 'playwright-core';import http from 'http';import fs from 'fs';import path from 'path';
const root=process.cwd(),types={'.html':'text/html','.js':'text/javascript','.json':'application/json'};
const srv=http.createServer((q,s)=>{const p=path.join(root,decodeURI(q.url.split('?')[0]));if(!p.startsWith(root)||!fs.existsSync(p)){s.writeHead(404);return s.end()}s.writeHead(200,{'content-type':types[path.extname(p)]||'text/plain'});fs.createReadStream(p).pipe(s)}).listen(0,'127.0.0.1');
await new Promise(r=>srv.on('listening',r));
const b=await chromium.launch({executablePath:'/usr/bin/chromium',args:['--use-angle=swiftshader','--enable-unsafe-swiftshader','--ignore-gpu-blocklist']});
const pg=await b.newPage({viewport:{width:1440,height:900}});pg.on('pageerror',e=>console.log('ERR',e.message));pg.on('console',m=>m.type()=='error'&&console.log(m.text()));
await pg.goto(`http://127.0.0.1:${srv.address().port}/scene.html`);await pg.waitForFunction('window.ready');
const pal=JSON.parse(fs.readFileSync('pal.json'));const jobs=JSON.parse(fs.readFileSync(process.argv[2]));const info={};fs.mkdirSync('out',{recursive:true});
for(const [n,o] of Object.entries(jobs)){if('icon' in o)await pg.evaluate(([k,p,bg])=>window.icon(k,p,bg),[o.icon,pal,o.bg]);else info[n]=await pg.evaluate(o=>window.draw(o),{...o,pal});
 const d=await pg.evaluate(q=>document.querySelector('canvas').toDataURL('image/jpeg',q),.9);fs.writeFileSync(`out/${n}.jpg`,Buffer.from(d.split(',')[1],'base64'))}
fs.writeFileSync(process.argv[2].replace('.json','.info.json'),JSON.stringify(info));await b.close();srv.close();
