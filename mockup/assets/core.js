/* AIntegra mockup — core: helpers, icons, data, router, modal, command palette */
'use strict';
const A = window.A = { routes:{}, cleanup:[], state:{} };
const $ = (s, r=document) => r.querySelector(s);
const $$ = (s, r=document) => [...r.querySelectorAll(s)];
const esc = s => String(s).replace(/[&<>"]/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c]));
A.esc = esc; A.$ = $; A.$$ = $$;

/* ---------- icons (24px stroke set) ---------- */
const P = {
  workflow:'<circle cx="5" cy="6" r="2.2"/><circle cx="19" cy="6" r="2.2"/><circle cx="12" cy="18" r="2.2"/><path d="M7 6h10M6 8l5 8M18 8l-5 8"/>',
  play:'<path d="M7 5l12 7-12 7z"/>', list:'<path d="M8 6h12M8 12h12M8 18h12M4 6h.01M4 12h.01M4 18h.01"/>',
  book:'<path d="M5 4h11a3 3 0 013 3v13H8a3 3 0 01-3-3z"/><path d="M5 17a3 3 0 013-3h11"/>',
  key:'<circle cx="8" cy="15" r="4"/><path d="M11 12l8-8M16 7l3 3M14 9l2 2"/>',
  plug:'<path d="M9 3v5M15 3v5M6 8h12v4a6 6 0 01-12 0zM12 18v3"/>',
  rocket:'<path d="M5 19c0-3 1-4 3-5l-2-2c4-6 9-8 13-8 0 4-2 9-8 13l-2-2c-1 2-2 3-4 4z"/><circle cx="15" cy="9" r="1.4"/>',
  shield:'<path d="M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6z"/>', search:'<circle cx="11" cy="11" r="6"/><path d="M20 20l-4.5-4.5"/>',
  sun:'<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M2 12h2M20 12h2M5 5l1.5 1.5M17.5 17.5L19 19M5 19l1.5-1.5M17.5 6.5L19 5"/>',
  moon:'<path d="M20 14.5A8 8 0 019.5 4 8 8 0 1020 14.5z"/>', plus:'<path d="M12 5v14M5 12h14"/>',
  eye:'<path d="M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
  check:'<path d="M5 12l5 5L20 7"/>', x:'<path d="M6 6l12 12M18 6L6 18"/>', chev:'<path d="M9 6l6 6-6 6"/>',
  bolt:'<path d="M13 2L4 14h7l-1 8 9-12h-7z"/>', split:'<path d="M12 4v6M12 10l-6 5v5M12 10l6 5v5"/>', merge:'<path d="M6 4v5l6 5v6M18 4v5l-6 5"/>',
  loop:'<path d="M4 12a6 6 0 016-6h8l-3-3M20 12a6 6 0 01-6 6H6l3 3"/>', tc:'<path d="M12 3l9 16H3z"/><path d="M12 10v4M12 17h.01"/>',
  code:'<path d="M8 7l-5 5 5 5M16 7l5 5-5 5M14 4l-4 16"/>', brain:'<path d="M9 4a3 3 0 00-3 3 3 3 0 00-2 5 3 3 0 002 5 3 3 0 006 0V7a3 3 0 00-3-3zM15 4a3 3 0 013 3 3 3 0 012 5 3 3 0 01-2 5 3 3 0 01-3 1"/>',
  db:'<ellipse cx="12" cy="6" rx="7" ry="3"/><path d="M5 6v12c0 1.7 3 3 7 3s7-1.3 7-3V6M5 12c0 1.7 3 3 7 3s7-1.3 7-3"/>',
  globe:'<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18"/>', clock:'<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  cloud:'<path d="M7 18a4 4 0 01-.5-8A6 6 0 0118 9a4.5 4.5 0 01-.5 9z"/>', mail:'<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M3 7l9 6 9-6"/>',
  msg:'<path d="M4 5h16v11H9l-5 4z"/>', file:'<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4"/>', branch:'<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="9" r="2"/><path d="M6 7v10M18 11c0 4-6 3-12 6"/>',
  mock:'<path d="M4 7h16v10H4zM8 7V4h8v3M9 12h6"/>', gear:'<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9L7 7M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1"/>',
  undo:'<path d="M9 14L4 9l5-5M4 9h10a6 6 0 010 12h-3"/>', redo:'<path d="M15 14l5-5-5-5M20 9H10a6 6 0 000 12h3"/>',
  panel:'<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M9 4v16"/>',
  up:'<path d="M12 19V5M5 12l7-7 7 7"/>', diff:'<path d="M8 3v12M4 7l4-4 4 4M16 21V9M12 17l4 4 4-4"/>', user:'<circle cx="12" cy="8" r="4"/><path d="M4 21c1-4 4-6 8-6s7 2 8 6"/>',
  tag:'<path d="M3 12V4h8l10 10-8 8z"/><circle cx="7.5" cy="8.5" r="1"/>', send:'<path d="M3 11l18-8-8 18-2-8z"/>', stop:'<rect x="6" y="6" width="12" height="12" rx="1"/>'
};
const icon = A.icon = n => `<svg class="i" viewBox="0 0 24 24" aria-hidden="true">${P[n]||P.gear}</svg>`;

/* ---------- agent type registry (palette) ---------- */
const CAT = { trigger:'--c-trigger', conn:'--c-conn', api:'--c-api', data:'--c-data', flow:'--c-flow', ai:'--c-ai' };
A.CAT = CAT;
const T = (id,label,cat,ic,sub,be,group)=>({id,label,cat,ic,sub,be,group});
A.TYPES = [
 // Triggers
 T('trigger.webhook','Webhook','trigger','globe','HTTP endpoint','rs','Triggers'), T('trigger.schedule','Schedule','trigger','clock','Cron / interval','rs','Triggers'),
 T('trigger.manual','Manual','trigger','play','Run from UI / API','rs','Triggers'), T('trigger.kafka','Kafka consumer','trigger','bolt','Topic message','cm','Triggers'),
 T('trigger.rabbit','RabbitMQ consumer','trigger','bolt','Queue message','rs','Triggers'), T('trigger.file','File / FTP poll','trigger','file','New file','cm','Triggers'),
 T('trigger.wf','Workflow event','trigger','branch','From another flow','rs','Triggers'),
 // Connectors
 T('kafka.produce','Kafka produce','conn','send','Publish event','rs','Connectors'), T('rabbit.publish','RabbitMQ publish','conn','send','Exchange / queue','rs','Connectors'),
 T('db.postgres','PostgreSQL','conn','db','Query / exec','rs','Connectors'), T('db.jdbc','JDBC','conn','db','Any JDBC DB','cm','Connectors'),
 T('redis','Redis','conn','db','Key / stream / pubsub','rs','Connectors'), T('mongo','MongoDB','conn','db','Documents','cm','Connectors'),
 T('elastic','Elasticsearch','conn','search','Index / search','cm','Connectors'), T('neo4j','Neo4j','conn','branch','Cypher','cm','Connectors'),
 T('pgvector','PGVector','conn','db','Vector search','rs','Connectors'), T('jms','ActiveMQ / JMS','conn','send','Queue / topic','cm','Connectors'),
 T('ftp','FTP / FTPS / SFTP','conn','file','Files','cm','Connectors'), T('aws','AWS (S3, SQS, SNS…)','conn','cloud','Amazon services','cm','Connectors'),
 T('azure','Azure (Blob, Bus…)','conn','cloud','Azure services','cm','Connectors'), T('gcp','Google Cloud','conn','cloud','Pub/Sub, Storage…','cm','Connectors'),
 T('graphql','GraphQL','conn','code','Query / mutation','rs','Connectors'), T('grpc','gRPC','conn','code','Unary / stream','rs','Connectors'),
 T('soap','SOAP / WSDL','conn','code','SOA web service','cm','Connectors'), T('keycloak','Keycloak','conn','key','Tokens / users','cm','Connectors'),
 T('ldap','LDAP','conn','user','Directory','cm','Connectors'), T('servicenow','ServiceNow','conn','gear','Table API','cm','Connectors'),
 T('zendesk','Zendesk','conn','msg','Tickets','cm','Connectors'), T('stripe','Stripe','conn','tag','Payments','cm','Connectors'),
 T('whatsapp','WhatsApp','conn','msg','Business messages','cm','Connectors'), T('xdm','X / Twitter DM','conn','msg','Direct messages','cm','Connectors'),
 T('smpp','SMPP','conn','msg','SMS','cm','Connectors'), T('asterisk','Asterisk','conn','gear','AMI / ARI','cm','Connectors'),
 T('reactive','Reactive Streams','conn','bolt','Back-pressured stream','rs','Connectors'), T('webhook.out','Webhook (outbound)','conn','send','Signed POST','rs','Connectors'),
 // API calls
 T('api.catalog','Catalog API call','api','book','Operation from catalog','rs','API calls'), T('api.http','HTTP/S request','api','globe','Direct call, no catalog','rs','API calls'),
 // Data
 T('data.format','Format (⇄ JSON)','data','code','XML, CSV, SOAP, YAML…','rs','Data'), T('data.map','Map','data','branch','Visual mapping','rs','Data'),
 T('data.transform','Transform (JSONata)','data','code','Declarative','rs','Data'), T('data.script','Script (JavaScript)','data','code','Custom logic','rs','Data'),
 T('data.filter','Filter','data','search','Keep matching','rs','Data'), T('data.validate','Validate','data','shield','JSON Schema','rs','Data'),
 T('data.setprop','Set property / variable','data','tag','Store a value','rs','Data'),
 // Flow
 T('flow.decision','Decision','flow','branch','If / else','rs','Flow control'), T('flow.switch','Switch','flow','branch','Multiple cases','rs','Flow control'),
 T('flow.loop','Loop','flow','loop','For each / while','rs','Flow control'), T('flow.try','Try / Catch / Finally','flow','tc','Error scope','rs','Flow control'),
 T('flow.parallel','Parallel','flow','split','Concurrent branches','rs','Flow control'), T('flow.delay','Delay','flow','clock','Wait','rs','Flow control'),
 T('flow.sub','Sub-workflow','flow','workflow','Call a workflow','rs','Flow control'), T('flow.respond','Respond','flow','up','Return to caller','rs','Flow control'),
 // Split & aggregate
 T('flow.split','Split','flow','split','Array → messages','rs','Split & Aggregate'), T('flow.aggregate','Aggregate','flow','merge','Messages → array','rs','Split & Aggregate'),
 // Async / sync
 T('flow.async','Async call','flow','bolt','Fire and continue','rs','Async / Sync'), T('flow.sync','Sync call','flow','play','Wait for result','rs','Async / Sync'),
 // AI
 T('ai.llm','LLM prompt','ai','brain','Local or hosted model','rs','AI & Agents'), T('ai.embed','Embeddings','ai','brain','Text → vector','rs','AI & Agents'),
 T('ai.agent','AI Agent (tools)','ai','brain','Bounded planner','rs','AI & Agents'), T('ai.rag','RAG query','ai','brain','Vector + LLM','rs','AI & Agents'),
 // Mock
 T('mock.source','Mock source','data','mock','Fake trigger data','rs','Mock & Test'), T('mock.assert','Assert','data','check','Test condition','rs','Mock & Test')
];
A.typeOf = id => A.TYPES.find(t=>t.id===id) || {id,label:id,cat:'flow',ic:'gear',sub:'',be:'rs'};

/* ---------- misc helpers ---------- */
A.fmtMs = ms => ms>=1000 ? (ms/1000).toFixed(ms>=10000?1:2)+' s' : Math.round(ms)+' ms';
A.hl = obj => { // JSON highlighter
  const s = typeof obj==='string'? obj : JSON.stringify(obj,null,2);
  return esc(s).replace(/(&quot;(?:\\.|[^&]|&(?!quot;))*?&quot;)(\s*:)?|\b(-?\d+(?:\.\d+)?)\b|(••••••)/g,
    (m,str,col,num,mask)=> mask? `<span class="m">${m}</span>` : str? (col? `<span class="k">${str}</span>${col}` : `<span class="s">${str}</span>`) : `<span class="n">${m}</span>`);
};
A.chip = (st,txt) => `<span class="chip ${({ok:'ok',success:'ok',succeeded:'ok',run:'run',running:'run',bad:'bad',failed:'bad',warn:'warn',queued:'mute',mute:'mute',cancelled:'mute',mock:'mock',waiting:'warn',skipped:'mute'})[st]||'mute'}">${txt||st}</span>`;
A.toast = (msg, bad) => { const d=document.createElement('div'); d.className='toast'+(bad?' bad':''); d.textContent=msg; $('#toast').append(d); setTimeout(()=>d.remove(),3200); };

/* ---------- modal ---------- */
A.modal = (title, body, buttons=[{t:'Close'}], cls='') => {
  const root = $('#modal-root');
  root.innerHTML = `<div class="scrim"><div class="modal ${cls}" role="dialog" aria-modal="true" aria-label="${esc(title)}"><div class="hd"><span class="grow">${title}</span><button class="btn sm" data-x aria-label="Close">${icon('x')}</button></div><div class="bd">${body}</div>${buttons.length?`<div class="ft">${buttons.map((b,i)=>`<button class="btn ${b.pri?'pri':''} ${b.bad?'bad':''}" data-b="${i}">${b.t}</button>`).join('')}</div>`:''}</div></div>`;
  const close = A.closeModal = () => root.innerHTML = '';
  $('[data-x]',root).onclick = close;
  $('.scrim',root).onmousedown = e => { if(e.target.classList.contains('scrim')) close(); };
  $$('[data-b]',root).forEach(b => b.onclick = () => { const f=buttons[b.dataset.b].fn; if(f && f(root)===false) return; close(); });
  return root;
};

/* ---------- router & nav ---------- */
const NAV = [
  ['workflows','Workflows','workflow'], ['executions','Executions','list'], ['catalog','API catalog','book'],
  ['variables','Variables','key'], ['connections','Connections','plug'], ['deployments','Deployments','rocket'], ['admin','Admin','shield']
];
A.route = (name, fn) => A.routes[name] = fn;
A.go = h => { location.hash = h; };
function renderNav(cur){
  $('#nav').innerHTML = `<div class="sub">Build</div>` + NAV.map(([k,l,i],n)=>{
    const extra = k==='executions' ? '<span class="live">live</span>' : '';
    return (k==='executions'?'<div class="sub">Operate</div>':'')+(k==='variables'?'<div class="sub">Manage</div>':'')+
      `<a href="#/${k}" class="${cur===k?'on':''}">${icon(i)}<span>${l}</span>${extra}</a>`;
  }).join('') + '<div class="sp"></div><a href="#/designer/wf_order_sync" class="'+(cur==='designer'?'on':'')+'">'+icon('branch')+'<span>Last opened: Order Sync</span></a>';
}
function dispatch(){
  A.cleanup.forEach(f=>{try{f()}catch(e){}}); A.cleanup = [];
  const parts = (location.hash||'#/workflows').slice(2).split('/');
  const name = parts[0] || 'workflows';
  renderNav(name);
  const view = $('#view'); view.innerHTML = ''; view.scrollTop = 0;
  (A.routes[name] || A.routes.workflows)(view, parts.slice(1));
}
window.addEventListener('hashchange', dispatch);

/* ---------- resizable panels (CSS variables on :root, persisted) ---------- */
const RT = document.documentElement; let stored = {};
try{ stored = JSON.parse(localStorage.getItem('ai-vars')||'{}'); }catch(e){}
const persist = () => { try{ localStorage.setItem('ai-vars', JSON.stringify(stored)); }catch(e){} };
A.getVar = (n,def) => parseFloat(RT.style.getPropertyValue(n)) || def;
A.setVar = (n,px) => { RT.style.setProperty(n,px+'px'); stored[n]=px; persist(); document.dispatchEvent(new CustomEvent('varchange',{detail:{name:n,value:px}})); };
A.resetVar = (n,def) => { RT.style.setProperty(n,def+'px'); stored[n]=def; persist(); document.dispatchEvent(new CustomEvent('varchange',{detail:{name:n,value:def}})); };
document.addEventListener('mousedown',e=>{
  const g = e.target.closest('.grip'); if(!g) return; e.preventDefault();
  const n=g.dataset.var, dir=+(g.dataset.dir||1), min=+(g.dataset.min||120), max=+(g.dataset.max||720), def=+g.dataset.def, y=g.dataset.axis==='y';
  const start=A.getVar(n,def), p0=y?e.clientY:e.clientX; document.body.classList.add('resizing'); g.classList.add('on');
  const mv=ev=>{ let w=start+dir*((y?ev.clientY:ev.clientX)-p0); w=Math.max(min,Math.min(max,w)); if(n==='--nav-w'&&w<110) w=56; if(n==='--pal-w'&&w<100) w=48; A.setVar(n,Math.round(w)); };
  const up=()=>{ document.removeEventListener('mousemove',mv); document.removeEventListener('mouseup',up); document.body.classList.remove('resizing'); g.classList.remove('on'); };
  document.addEventListener('mousemove',mv); document.addEventListener('mouseup',up);
});
document.addEventListener('dblclick',e=>{ const g=e.target.closest('.grip'); if(g) A.resetVar(g.dataset.var,+g.dataset.def); });
document.addEventListener('varchange',e=>{ if(e.detail.name==='--nav-w'){ $('#app').classList.toggle('nc', e.detail.value<110); } });
function applyStored(){ Object.entries(stored).forEach(([n,v])=>RT.style.setProperty(n,v+'px')); $('#app').classList.toggle('nc', A.getVar('--nav-w',208)<110); }
A.navPrev = 208;
function toggleNav(){ const w=A.getVar('--nav-w',208); if(w<110){ A.setVar('--nav-w',A.navPrev>=110?A.navPrev:208); } else { A.navPrev=w; A.setVar('--nav-w',56); } }

/* ---------- floating windows ---------- */
A.winZ = 35;
A.front = el => { el.style.zIndex = ++A.winZ; };
A.makeWin = function(el, key, def){
  let W = null; try{ W = JSON.parse(localStorage.getItem('ai-win-'+key)||'null'); }catch(e){}
  W = W || Object.assign({}, def);
  const save = () => { try{ localStorage.setItem('ai-win-'+key, JSON.stringify(W)); }catch(e){} };
  const place = () => { W.x=Math.min(Math.max(0,W.x),innerWidth-140); W.y=Math.min(Math.max(44,W.y),innerHeight-60); Object.assign(el.style,{left:W.x+'px',top:W.y+'px',width:W.w+'px',height:W.h+'px'}); };
  place();
  el.addEventListener('mousedown',e=>{
    A.front(el);
    const h=e.target.closest('.wh'); if(!h||e.target.closest('button,select,input')||el.classList.contains('max')) return; e.preventDefault();
    const sx=e.clientX, sy=e.clientY, ox=W.x, oy=W.y; document.body.classList.add('dragwin');
    const mv=ev=>{ W.x=ox+ev.clientX-sx; W.y=oy+ev.clientY-sy; place(); };
    const up=()=>{ document.removeEventListener('mousemove',mv); document.removeEventListener('mouseup',up); document.body.classList.remove('dragwin'); save(); };
    document.addEventListener('mousemove',mv); document.addEventListener('mouseup',up);
  });
  el.addEventListener('dblclick',e=>{ if(e.target.closest('.wh')&&!e.target.closest('button,select,input')) el.classList.toggle('max'); });
  const ro = new ResizeObserver(()=>{ if(el.classList.contains('hide')||el.classList.contains('max')||!el.offsetWidth) return; W.w=el.offsetWidth; W.h=el.offsetHeight; save(); }); ro.observe(el);
  A.front(el);
  return { place, W, destroy:()=>ro.disconnect() };
};
A.openWin = function(id, o){
  const ex = document.getElementById('win-'+id);
  if(ex){ ex.classList.remove('hide'); A.front(ex); return ex.api; }
  const el = document.createElement('div'); el.className='win'; el.id='win-'+id; el.setAttribute('role','dialog'); el.setAttribute('aria-label',o.title);
  el.innerHTML = `<div class="hd wh" title="Drag to move · double-click to maximize"><span class="ic" style="background:var(${o.color||'--c-data'})">${icon(o.icon||'code')}</span><div style="flex:1;min-width:0"><b>${esc(o.title)}</b><span class="mute mono">${esc(o.sub||'')}</span></div><button class="btn sm" data-wmax title="Maximize / restore" aria-label="Maximize">⤢</button><button class="btn sm" data-wx title="Close" aria-label="Close">✕</button></div><div class="wb ${o.flush?'flush':''}"></div>`;
  document.body.append(el);
  const m = A.makeWin(el, o.key||id, {x:o.x||140,y:o.y||90,w:o.w||720,h:o.h||520});
  const api = el.api = { el, body:$('.wb',el), close(){ m.destroy(); el.remove(); } };
  $('[data-wx]',el).onclick = api.close; $('[data-wmax]',el).onclick = () => el.classList.toggle('max');
  A.cleanup.push(api.close);
  return api;
};

/* ---------- theme ---------- */
function setTheme(t){ document.documentElement.dataset.theme=t; $('#theme').innerHTML = icon(t==='dark'?'sun':'moon'); try{localStorage.setItem('ai-theme',t)}catch(e){} }

/* ---------- command palette ---------- */
function openPalette(){
  const cmds = [
    ...NAV.map(([k,l])=>({t:'Go to '+l, h:'#/'+k, k:'navigate'})),
    {t:'Open workflow: Order Sync', h:'#/designer/wf_order_sync', k:'workflow'},
    {t:'Open workflow: Customer Onboarding', h:'#/designer/wf_onboard', k:'workflow'},
    {t:'Upload API schema…', h:'#/catalog/upload', k:'catalog'},
    {t:'New variable…', h:'#/variables/new', k:'variables'},
    {t:'Deploy Order Sync v12 to test', h:'#/deployments/deploy', k:'deploy'},
    {t:'Toggle light / dark theme', fn:()=>setTheme(document.documentElement.dataset.theme==='dark'?'light':'dark'), k:'view'}
  ];
  const root = A.modal('Command palette',`<div class="pal"><input id="pq" placeholder="Type a command or search…" autocomplete="off"><ul id="pl"></ul></div>`,[]);
  const hd = $('.hd',root); hd.style.display='none'; $('.modal',root).classList.add('pal'); $('.bd',root).style.padding='0';
  let sel = 0, list = cmds;
  const draw = () => { $('#pl').innerHTML = list.map((c,i)=>`<li class="${i===sel?'on':''}" data-i="${i}">${esc(c.t)}<span>${c.k}</span></li>`).join('') || '<li>No match</li>'; };
  const run = c => { A.closeModal(); if(!c) return; if(c.fn) c.fn(); else { A.go(c.h.split('/').slice(0,2).join('/')==='#/catalog'&&c.h.endsWith('upload')?'#/catalog':c.h); if(c.h.endsWith('/upload')) setTimeout(()=>A.openUpload&&A.openUpload(),50); if(c.h.endsWith('/new')) setTimeout(()=>A.openNewVar&&A.openNewVar(),50); if(c.h.endsWith('/deploy')) setTimeout(()=>A.openDeploy&&A.openDeploy(),50);} };
  const q = $('#pq'); q.focus(); draw();
  q.oninput = () => { list = cmds.filter(c=>c.t.toLowerCase().includes(q.value.toLowerCase())); sel=0; draw(); };
  q.onkeydown = e => { if(e.key==='ArrowDown'){sel=Math.min(sel+1,list.length-1);draw();e.preventDefault()} if(e.key==='ArrowUp'){sel=Math.max(sel-1,0);draw();e.preventDefault()} if(e.key==='Enter') run(list[sel]); if(e.key==='Escape') A.closeModal(); };
  $('#pl').onclick = e => { const li=e.target.closest('li[data-i]'); if(li) run(list[li.dataset.i]); };
}

window.addEventListener('DOMContentLoaded', () => {
  let t='light'; try{t=localStorage.getItem('ai-theme')||'light'}catch(e){}
  setTheme(t); applyStored(); $('#navtog').innerHTML=icon('panel'); $('#navtog').onclick=toggleNav;
  $('#theme').onclick = () => setTheme(document.documentElement.dataset.theme==='dark'?'light':'dark');
  $('#openpal').onclick = openPalette;
  document.addEventListener('keydown', e => { if((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='k'){ e.preventDefault(); openPalette(); } });
  $('#env').onchange = e => A.toast('Environment switched to '+e.target.value);
  dispatch();
});
