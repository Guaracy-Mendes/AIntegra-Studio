/* AIntegra mockup — executions list, task tree, task detail, playback */
'use strict';
(function(){
const {$,$$,esc,icon,chip,fmtMs,toast,hl} = A;

/* ---------- list data ---------- */
let seq = 100;
const EX = [
  {id:'exe_01HZ4F8K2',wf:'Order Sync',ver:'v12',trg:'webhook',st:'failed',env:'prod',ago:'1 min ago',du:2250,kind:'fail'},
  {id:'exe_01HZ4F7Q9',wf:'Order Sync',ver:'v12',trg:'webhook',st:'succeeded',env:'prod',ago:'1 min ago',du:412,kind:'ok'},
  {id:'exe_01HZ4F6M3',wf:'Stock Level Alerts',ver:'v21',trg:'kafka',st:'succeeded',env:'prod',ago:'2 min ago',du:188,kind:'ok'},
  {id:'exe_01HZ4F5A1',wf:'Customer Onboarding',ver:'v7',trg:'schedule',st:'succeeded',env:'test',ago:'4 min ago',du:1340,kind:'ok'},
  {id:'exe_01HZ4F4C8',wf:'Support Ticket Triage',ver:'v3',trg:'webhook',st:'waiting',env:'test',ago:'6 min ago',du:0,kind:'ok'},
  {id:'exe_01HZ4F3D0',wf:'Order Sync',ver:'v12',trg:'webhook',st:'succeeded',env:'prod',ago:'7 min ago',du:397,kind:'ok'},
  {id:'exe_01HZ4F2P5',wf:'Stock Level Alerts',ver:'v21',trg:'kafka',st:'failed',env:'prod',ago:'9 min ago',du:3010,kind:'fail'},
  {id:'exe_01HZ4F1V7',wf:'Invoice to ERP',ver:'v4',trg:'rabbitmq',st:'cancelled',env:'dev',ago:'12 min ago',du:640,kind:'ok'},
  {id:'exe_01HZ4F0X2',wf:'Order Sync',ver:'v11',trg:'webhook',st:'succeeded',env:'test',ago:'15 min ago',du:455,kind:'ok'}
];
const LIVE = [{id:'exe_01HZ4FA01',wf:'Order Sync',ver:'v12',trg:'webhook',st:'running',env:'prod',ago:'just now',du:0,kind:'run',t0:Date.now()}];
A.exec = () => [...LIVE,...EX];

A.route('executions',(v,args)=>{
  if(args[0]) return detail(v,args[0]);
  let f = {st:'',wf:'',q:'',env:''}, live = true;
  v.innerHTML = `<div class="page"><div class="bar"><div><h1>Executions</h1><p class="lead" style="margin:0">Every triggered workflow run, updated live. Select one to see its tasks.</p></div><div class="grow"></div>
    <label style="display:flex;gap:6px;align-items:center"><input type="checkbox" id="lv" checked> Live updates</label></div>
    <div class="bar"><input class="t" id="q" placeholder="Search id, workflow, correlation id…" style="width:260px">
      <select class="t" id="fs"><option value="">All statuses</option><option>running</option><option>succeeded</option><option>failed</option><option>waiting</option><option>cancelled</option></select>
      <select class="t" id="fw"><option value="">All workflows</option><option>Order Sync</option><option>Stock Level Alerts</option><option>Customer Onboarding</option><option>Invoice to ERP</option><option>Support Ticket Triage</option></select>
      <select class="t" id="fe"><option value="">All environments</option><option>prod</option><option>test</option><option>dev</option></select>
      <select class="t"><option>Last hour</option><option>Last 24 hours</option><option>Last 7 days</option></select><span class="grow"></span><button class="btn" id="bc">Cancel selected</button><button class="btn" id="br">Re-run selected</button></div>
    <div class="stat" id="stat"></div>
    <table class="g"><thead><tr><th style="width:26px"><input type="checkbox" aria-label="Select all"></th><th>Execution</th><th>Workflow</th><th>Version</th><th>Trigger</th><th>Env</th><th>Status</th><th>Duration</th><th>Started</th></tr></thead><tbody id="rows"></tbody></table></div>`;
  const draw = () => {
    const all = A.exec().filter(e=>(!f.st||e.st===f.st)&&(!f.wf||e.wf===f.wf)&&(!f.env||e.env===f.env)&&(!f.q||(e.id+e.wf).toLowerCase().includes(f.q.toLowerCase())));
    $('#rows').innerHTML = all.map(e=>`<tr class="click" data-id="${e.id}"><td><input type="checkbox" aria-label="Select ${e.id}"></td><td class="mono">${e.id}</td><td><b>${esc(e.wf)}</b></td><td><span class="pill">${e.ver}</span></td><td>${e.trg}</td><td>${e.env}</td><td>${chip(e.st==='running'?'run':e.st)}</td><td class="mono">${e.st==='running'?fmtMs(Date.now()-e.t0):e.du?fmtMs(e.du):'—'}</td><td class="mute">${e.ago}</td></tr>`).join('') || '<tr><td colspan="9"><div class="empty">No executions match these filters. Clear a filter or widen the time range.</div></td></tr>';
    $$('#rows tr.click').forEach(tr=>tr.onclick=e=>{ if(e.target.type==='checkbox') return; A.go('#/executions/'+tr.dataset.id); });
    const c = s=>A.exec().filter(e=>e.st===s).length;
    $('#stat').innerHTML = `<div><b>${c('running')}</b><span>running</span></div><div><b>${c('succeeded')}</b><span>succeeded</span></div><div><b class="bad-t">${c('failed')}</b><span>failed</span></div><div><b>${c('waiting')}</b><span>waiting</span></div>`;
  };
  $('#q').oninput=e=>{f.q=e.target.value;draw()}; $('#fs').onchange=e=>{f.st=e.target.value;draw()}; $('#fw').onchange=e=>{f.wf=e.target.value;draw()}; $('#fe').onchange=e=>{f.env=e.target.value;draw()};
  $('#lv').onchange=e=>{live=e.target.checked}; $('#bc').onclick=()=>toast('Cancel requested for selected executions'); $('#br').onclick=()=>toast('Re-run queued');
  draw();
  const iv = setInterval(()=>{ if(!live) return; const r=LIVE.find(x=>x.st==='running');
    if(r && Date.now()-r.t0>6000){ r.st='succeeded'; r.du=Date.now()-r.t0; r.ago='just now'; EX.unshift(r); LIVE.splice(LIVE.indexOf(r),1); }
    if(!LIVE.length || Math.random()<.25){ LIVE.push({id:'exe_01HZ4FB'+(seq++),wf:['Order Sync','Stock Level Alerts','Customer Onboarding'][Math.floor(Math.random()*3)],ver:'v12',trg:'webhook',st:'running',env:'prod',ago:'just now',du:0,kind:'run',t0:Date.now()}); }
    draw(); },1500);
  A.cleanup.push(()=>clearInterval(iv));
});

/* ---------- task model ---------- */
function buildTasks(kind){
  const T=[]; const add=o=>T.push(Object.assign({st:'ok',att:1,d:0},o));
  const fail = kind==='fail';
  add({id:'t1',nm:'Webhook',sub:'POST /orders',s:0,du:4,node:'t1',ty:'trigger.webhook'});
  add({id:'f1',nm:'XML → JSON',sub:'format adapter',s:4,du:2,node:'f1',ty:'data.format'});
  const loopAt=T.length; add({id:'loop1',nm:'Loop · items',sub:'5 iterations',s:6,du:0,node:'loop1',ty:'flow.loop',par:1});
  let t=8;
  for(let i=0;i<5;i++){
    const bad = fail && i===3, skip = fail && i>3;
    const itSt = skip?'skipped':bad?'failed':'ok';
    const it={id:'it'+i,nm:'Iteration '+i,sub:'item '+['A-1','B-7','C-3','D-9','E-2'][i],d:1,s:t,du:0,st:itSt,par:1,p:'loop1',node:'loop1',ty:'iteration'};
    T.push(it);
    const cdu = bad?2105:skip?0:36+i*3;
    add({id:'c1_'+i,p:'it'+i,d:2,nm:'Get customer',sub:'CRM API v3 · getCustomer',s:t,du:cdu,node:'c1',ty:'api.catalog',st:itSt,att:bad?3:1,mock:false});
    add({id:'m1_'+i,p:'it'+i,d:2,nm:'Map order line',sub:'map',s:t+cdu,du:skip||bad?0:2,node:'m1',ty:'data.map',st:skip||bad?'skipped':'ok'});
    it.du = cdu + (skip||bad?0:2); t += it.du+ (skip?0:2);
  }
  T[loopAt].du = t-6; T[loopAt].st = fail?'failed':'ok';
  const sk = fail?'skipped':'ok';
  add({id:'d1',nm:'Total > 1000?',sub:fail?'':'true → publish',s:t,du:fail?0:1,node:'d1',ty:'flow.decision',st:sk});
  add({id:'try1',nm:'Try / Catch / Finally',sub:'error scope',s:t+1,du:fail?0:150,node:'try1',ty:'flow.try',st:sk,par:1});
  add({id:'k1',p:'try1',d:1,nm:'Publish order',sub:'kafka_main · orders.created',s:t+1,du:fail?0:112,node:'k1',ty:'kafka.produce',st:sk});
  add({id:'h1',p:'try1',d:1,nm:'Alert on failure',sub:'catch lane',s:t+113,du:0,node:'h1',ty:'api.http',st:'skipped'});
  add({id:'l1',p:'try1',d:1,nm:'Audit log',sub:'finally lane',s:t+113,du:fail?0:6,node:'l1',ty:'data.setprop',st:sk});
  add({id:'r1',nm:'200 OK',sub:'respond',s:t+160,du:fail?0:3,node:'r1',ty:'flow.respond',st:sk});
  if(kind==='run'||kind==='ok') T.forEach(x=>{ if(x.st==='skipped'&&x.id!=='h1'&&!/^it|c1_|m1_/.test(x.id)) x.st='ok'; });
  if(kind==='ok'||kind==='run'){ const h=T.find(x=>x.id==='h1'); h.st='skipped'; }
  if(kind==='run') T.forEach(x=>{ x.s*=14; x.du*=14; });
  return T;
}
function statusAt(x,now,kind){ if(kind!=='run') return x.st; if(x.st==='skipped') return now>=x.s?'skipped':'queued'; if(now>=x.s+x.du) return 'ok'; if(now>=x.s) return 'run'; return 'queued'; }
const dotCls = s => ({ok:'ok',failed:'bad',run:'run',skipped:'skip',queued:'skip'})[s]||'skip';

function detailFor(x){
  const bad = x.st==='failed';
  const input = x.ty==='api.catalog' ? {request:{method:'GET',url:'https://crm.internal/api/customers/'+(bad?'C-1042':'C-77'),headers:{Authorization:'Bearer ••••••',Accept:'application/json'},query:{fields:'name,tier,email'}}} : x.ty==='kafka.produce' ? {topic:'orders.created',key:'C-1042',payload:{orderId:'SO-88121',total:1280.5}} : {body:{customerId:'C-1042',total:1280.5,items:[{sku:'A-1',qty:2},{sku:'B-7',qty:1}]},headers:{'content-type':'application/xml'},properties:{topic:'orders.created'}};
  const output = bad||x.st==='skipped'||x.st==='queued'||x.st==='run' ? null : x.ty==='api.catalog' ? {status:200,body:{id:'C-1042',name:'Acme Ltd',tier:'gold'}} : x.ty==='kafka.produce' ? {partition:3,offset:182233,timestampMs:1765893661120} : {body:{customerId:'C-1042',total:1280.5,currency:'EUR'},properties:{customer:{id:'C-1042'}}};
  const t0='12:00:58.2';
  const logs = [['.211','INFO','task.started attempt 1'],['.214','DEBUG','input resolved: url=${prop.crm.baseUrl}/customers/${item.customerId}']];
  if(bad) logs.push(['.902','WARN','HTTP 502 from crm.internal — retry 1/3 in 500 ms'],['.470','WARN','attempt 2: connect timeout after 5000 ms — retry 2/3 in 1000 ms'],['1.050','ERROR','attempt 3: UPSTREAM_ERROR 502 Bad Gateway'],['1.052','ERROR','task.failed — no catch scope; failing workflow']);
  else if(x.st==='ok') logs.push(['.250','INFO','task.output 200 OK ('+x.du+' ms)'],['.251','INFO','task.finished']);
  else if(x.st==='skipped') logs.length=0, logs.push(['.000','INFO','task.skipped — previous task failed']);
  return {input,output,logs,t0};
}
const CAUSE = [['UPSTREAM_ERROR','HTTP 502 Bad Gateway from https://crm.internal/api/customers/C-1042','retryable · attempt 3 of 3 · task c1 · workflow Order Sync v12'],['ConnectTimeout','connect to crm.internal:443 timed out after 5000 ms','reqwest::Error { kind: Request, source: TimedOut }'],['Network','upstream health check failing since 11:58:12','CRM gateway returned 502 for 14 of the last 20 calls']];

/* ---------- detail ---------- */
function detail(v,id){
  const e = A.exec().find(x=>x.id===id) || EX[0];
  const kind = e.kind==='run' ? 'run' : e.st==='failed' ? 'fail' : 'ok';
  const tasks = buildTasks(kind); const total = Math.max(...tasks.map(x=>x.s+x.du));
  let selId = kind==='fail' ? 'c1_3' : 'c1_0', tab = kind==='fail'?'Error':'Output', view='Tree', now = kind==='run'?0:total, play=false, follow = kind==='run';
  const collapsed = new Set(kind==='fail'?['it0','it1','it2','it4']:['it0','it1','it2','it3','it4']); let lvl='ALL', q='';
  const wfModel = A.wfModel;
  v.innerHTML = `<div class="page" style="max-width:none"><div class="bar"><a href="#/executions">‹ Executions</a><h1 style="margin:0 0 0 8px" class="mono">${e.id}</h1><span id="stc"></span><div class="grow"></div>
    <button class="btn" id="rr">${icon('play')} Re-run</button><button class="btn" id="rf">Re-run from failed task</button><button class="btn" id="od">Open v12 in designer</button>${kind==='run'?'<button class="btn bad" id="cx">Cancel</button>':''}</div>
    <dl class="kv" style="grid-template-columns:90px 1fr 90px 1fr 90px 1fr;margin-bottom:14px"><dt>Workflow</dt><dd><a href="#/designer/wf_order_sync">${esc(e.wf)}</a> <span class="pill">${e.ver}</span></dd><dt>Trigger</dt><dd>${e.trg} · POST /orders</dd><dt>Environment</dt><dd>${e.env} · deployment dep_58</dd><dt>Started</dt><dd>12:00:58.204</dd><dt>Duration</dt><dd id="dur"></dd><dt>Correlation</dt><dd class="mono">cor_7f3a91</dd></dl>
    <div class="exgrid"><div><div class="bar" style="margin-bottom:8px"><div class="seg"><button data-vw="Tree" class="on">Task tree</button><button data-vw="Diagram">Diagram overlay</button></div><span class="grow"></span><label><input type="checkbox" id="fl" ${follow?'checked':''}> Follow live</label></div><div id="left"></div></div><div class="grip in" data-var="--ex-l" data-def="560" data-min="320" data-max="1100" title="Drag to resize · double-click to reset"></div><div class="card" id="det"></div></div>
    <div class="gantt"><div class="grip in y" data-var="--g-h" data-def="230" data-axis="y" data-dir="-1" data-min="60" data-max="700" title="Drag to resize · double-click to reset"></div><div class="head"><button class="btn sm" id="pp">${icon('play')} Play</button><b>Step playback</b><input type="range" id="sc" min="0" max="${total}" value="${now}" aria-label="Playback position"><span class="mono" id="tm"></span></div><div class="plane" id="plane"></div></div></div>`;
  const rows = () => { const out=[]; tasks.forEach(x=>{ let p=x.p, hide=false; while(p){ if(collapsed.has(p)) hide=true; p=(tasks.find(y=>y.id===p)||{}).p; } if(!hide) out.push(x); }); return out; };
  const stOf = x => statusAt(x,now,kind);
  function drawStatus(){
    const sts = tasks.filter(x=>!x.par).map(stOf); const s = kind==='run'? (now>=total?'succeeded':'running') : e.st;
    $('#stc').innerHTML = chip(s==='running'?'run':s) + (kind==='fail'?` <span class="bad-t">1 task failed after 3 attempts</span>`:'');
    $('#dur').textContent = kind==='run'? fmtMs(Math.min(now,total))+(now<total?' · running':'') : fmtMs(total);
    $('#tm').textContent = `${fmtMs(now)} / ${fmtMs(total)}`;
  }
  function drawLeft(){
    const L=$('#left');
    if(view==='Tree'){
      L.innerHTML = `<div class="tree">${rows().map(x=>{ const s=stOf(x), kids=tasks.some(y=>y.p===x.id); const cur = now>=x.s && now<x.s+Math.max(x.du,1) && kind!=='ok';
        return `<div class="tr ${selId===x.id?'sel':''} ${now<x.s?'dim':''} ${cur&&!x.par?'now':''}" data-id="${x.id}" style="padding-left:${8+x.d*18}px"><div class="nm"><span class="caret" data-c="${x.id}">${kids?(collapsed.has(x.id)?'▸':'▾'):''}</span><span class="dot ${dotCls(s)}"></span><span class="t"><b>${esc(x.nm)}</b> <span class="mute">${esc(x.sub)}</span></span>${x.att>1?` <span class="chip warn plain">attempt ${x.att}/3</span>`:''}${x.mock?' <span class="chip mock plain">mock</span>':''}</div><div class="du">${s==='skipped'||s==='queued'?'—':fmtMs(Math.min(x.du,Math.max(0,now-x.s)||x.du))}</div></div>`; }).join('')}</div>`;
      $$('.tr',L).forEach(r=>r.onclick=ev=>{ const c=ev.target.closest('[data-c]'); if(c&&c.textContent.trim()){ const k=c.dataset.c; collapsed.has(k)?collapsed.delete(k):collapsed.add(k); drawLeft(); return; } selId=r.dataset.id; tab=(tasks.find(x=>x.id===selId).st==='failed')?'Error':'Output'; drawLeft(); drawDet(); });
    } else {
      L.innerHTML = '<div class="cv" id="ovc" style="height:420px;border:1px solid var(--line);border-radius:6px"></div>';
      const status={}; wfModel.nodes.forEach(n=>{ const xs=tasks.filter(t=>t.node===n.id&&!/^it/.test(t.id)); if(!xs.length) return; const ss=xs.map(stOf); status[n.id]= ss.includes('failed')?'bad': ss.includes('run')?'run': ss.every(s=>s==='skipped'||s==='queued')?'skip':'ok'; });
      A.renderCanvas($('#ovc'),wfModel,{readonly:1,status,view:{x:5,y:5,k:.5},onSelect:n=>{ if(!n) return; const t=tasks.find(x=>x.node===n.id&&!/^it/.test(x.id)&&x.st==='failed')||tasks.find(x=>x.node===n.id&&!/^it/.test(x.id)); if(t){selId=t.id;tab=t.st==='failed'?'Error':'Output';drawDet();} }});
    }
  }
  function drawDet(){
    const x = tasks.find(t=>t.id===selId) || tasks[0]; const d = detailFor(x); const s=stOf(x); const bad = x.st==='failed' && s==='failed';
    const tabs = ['Input','Output','Logs','Error','Timeline'];
    $('#det').innerHTML = `<div class="hd"><span class="dot ${dotCls(s)}"></span><b>${esc(x.nm)}</b><span class="mute">${esc(x.sub)}</span><span style="margin-left:auto">${chip(s==='run'?'run':s==='ok'?'succeeded':s)}</span></div><div class="bd"><div class="tabs">${tabs.map(t=>`<button class="${t===tab?'on':''}" data-t="${t}">${t}${t==='Error'&&bad?' <span class="chip bad plain">1</span>':''}</button>`).join('')}</div><div id="tb"></div></div>`;
    $$('#det .tabs button').forEach(b=>b.onclick=()=>{tab=b.dataset.t;drawDet();});
    const tb=$('#tb');
    if(tab==='Input') tb.innerHTML = `<p class="mute" style="margin-top:0">Resolved input envelope · secrets masked</p><div class="out json">${hl(d.input)}</div>`;
    else if(tab==='Output') tb.innerHTML = d.output ? `<div style="display:flex;gap:10px;margin-bottom:6px"><span class="mute">Output envelope · ${x.du?fmtMs(x.du):'—'}</span><span class="grow"></span><button class="btn sm" id="df">Diff with input</button></div><div class="out json">${hl(d.output)}</div>` : `<div class="empty">${bad?'This task produced no output because it failed. See the Error tab.':s==='skipped'?'This task did not run.':'Waiting for output…'}</div>`;
    else if(tab==='Logs'){ tb.innerHTML = `<div style="display:flex;gap:8px;margin-bottom:6px"><select class="t" id="ll"><option>ALL</option><option>DEBUG</option><option>INFO</option><option>WARN</option><option>ERROR</option></select><input class="t" id="lq" placeholder="Search logs" style="flex:1"><span class="chip run">live tail</span></div><div class="logs" id="lg"></div>`;
      const dl=()=>{ $('#lg').innerHTML = d.logs.filter(l=>(lvl==='ALL'||l[1]===lvl)&&l[2].toLowerCase().includes(q.toLowerCase())).map(l=>`<div><span class="L-DEBUG">${d.t0}${l[0]}</span> <span class="L-${l[1]}">${l[1].padEnd(5)}</span> ${esc(l[2])}</div>`).join('')||'<span class="L-DEBUG">No log lines match.</span>'; $('#lg').scrollTop=1e5; };
      $('#ll').value=lvl; $('#lq').value=q; $('#ll').onchange=e=>{lvl=e.target.value;dl()}; $('#lq').oninput=e=>{q=e.target.value;dl()}; dl(); }
    else if(tab==='Error') tb.innerHTML = bad ? CAUSE.map((c,i)=>`<div class="cause ${i?'c'+(i+1):''}"><b>${c[0]}</b> — ${esc(c[1])}<div class="mono mute">${esc(c[2])}</div></div>`).join('')+`<p class="mute">Retry policy: exponential, 3 attempts. No catch scope surrounds this task, so the workflow failed. <a href="#/designer/wf_order_sync">Open in designer</a></p>` : `<div class="empty">No errors for this task.</div>`;
    else tb.innerHTML = `<dl class="kv"><dt>Agent type</dt><dd class="mono">${x.ty}</dd><dt>Started</dt><dd>+${fmtMs(x.s)}</dd><dt>Duration</dt><dd>${x.du?fmtMs(x.du):'—'}</dd><dt>Attempts</dt><dd>${x.att}</dd><dt>Backend</dt><dd>${/catalog|kafka/.test(x.ty)?'Camel runtime (gRPC) · kafka_main':'native Rust agent'}</dd><dt>Mocked</dt><dd>${x.mock?'yes':'no'}</dd><dt>Property changes</dt><dd class="mono">${x.id.startsWith('c1')?'prop.customer ← {…}':'—'}</dd></dl>`;
  }
  function drawGantt(){
    const flat = tasks.filter(x=>!x.par);
    $('#plane').innerHTML = `<div class="cursor" id="cur" style="left:${now/total*100}%"></div>`+flat.map(x=>{ const s=stOf(x); const w=Math.max(x.du/total*100,.4); const cls = s==='failed'?'bad':s==='run'?'run':''; return `<div class="row"><span class="lbl">${esc(x.nm)}${x.id.includes('_')?' #'+x.id.split('_')[1]:''}</span>${s==='skipped'||s==='queued'?'':`<div class="bar2 ${cls}" style="left:${x.s/total*100}%;width:${w}%"></div>`}</div>`; }).join('');
  }
  const refresh = () => { drawStatus(); if(view==='Tree') drawLeft(); drawGantt(); $('#sc').value = now; };
  $$('[data-vw]').forEach(b=>b.onclick=()=>{ view=b.dataset.vw; $$('[data-vw]').forEach(x=>x.classList.toggle('on',x===b)); drawLeft(); });
  $('#sc').oninput=e=>{ now=+e.target.value; follow=false; $('#fl').checked=false; refresh(); };
  $('#pp').onclick=()=>{ play=!play; $('#pp').innerHTML = play? icon('stop')+' Pause' : icon('play')+' Play'; if(play&&now>=total) now=0; };
  $('#fl').onchange=e=>{ follow=e.target.checked; };
  $('#rr').onclick=()=>toast('Re-run queued as exe_01HZ4FC77'); $('#rf').onclick=()=>toast(kind==='fail'?'Re-running from “Get customer #3” with the same input':'Nothing failed in this execution'); $('#od').onclick=()=>A.go('#/designer/wf_order_sync');
  if($('#cx')) $('#cx').onclick=()=>{ now=total; toast('Cancel requested'); };
  drawStatus(); drawLeft(); drawDet(); drawGantt();
  const iv = setInterval(()=>{ if(kind==='run' && follow && now<total){ now=Math.min(total, now+250); refresh(); drawDet(); } else if(play){ now=Math.min(total, now+Math.max(total/120,2)); if(now>=total){play=false;$('#pp').innerHTML=icon('play')+' Play';} refresh(); } },120);
  A.cleanup.push(()=>clearInterval(iv));
}
})();
