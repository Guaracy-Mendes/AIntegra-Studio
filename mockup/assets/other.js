/* AIntegra mockup — catalog, variables, connections, deployments, admin */
'use strict';
(function(){
const {$,$$,esc,icon,chip,toast,hl} = A;

/* ================= API catalog ================= */
const APIS = [
  {id:'crm',name:'CRM API',kind:'OpenAPI 3.1',vers:['v4','v3','v2','v1'],latest:'v4',ops:42,used:3,tag:'customers'},
  {id:'orders',name:'Orders API',kind:'OpenAPI 3.0',vers:['v2','v1'],latest:'v2',ops:18,used:2,tag:'sales'},
  {id:'pay',name:'Payments API',kind:'OpenAPI 3.0',vers:['v1'],latest:'v1',ops:11,used:1,tag:'finance'},
  {id:'legacy',name:'Legacy Inventory (SOAP)',kind:'WSDL 1.1',vers:['v1'],latest:'v1',ops:7,used:1,tag:'legacy'}
];
A.openUpload = function(){
  A.modal('Upload API schema',`<div class="seg" id="um" style="margin-bottom:12px">${['File','URL','Paste'].map((m,i)=>`<button class="${i?'':'on'}">${m}</button>`).join('')}</div>
    <div class="drop" id="dz">Drop an OpenAPI (2/3.0/3.1), AsyncAPI, GraphQL SDL, WSDL or .proto file<br><small>or click to browse · max 20 MB</small></div>
    <div id="rep" style="margin-top:12px"></div>
    <div class="fld" style="margin-top:12px"><label>Add as</label><select class="t" id="tgt"><option>New API</option><option>New version of CRM API (v5)</option><option>New version of Orders API (v3)</option></select></div>`,
    [{t:'Cancel'},{t:'Add to catalog',pri:1,fn:()=>{ if(!$('#rep').innerHTML){ toast('Parse a file first',1); return false; } toast('Added “Shipping API v1” to the catalog'); A.go('#/catalog'); }}]);
  $('#dz').onclick=()=>parse();
  $('#dz').ondragover=e=>{e.preventDefault();$('#dz').classList.add('over')};
  $('#dz').ondrop=e=>{e.preventDefault();parse()};
  $$('#um button').forEach(b=>b.onclick=()=>{$$('#um button').forEach(x=>x.classList.toggle('on',x===b));});
  function parse(){ $('#rep').innerHTML = `<div class="card"><div class="hd">${icon('check')} shipping-openapi.yaml — OpenAPI 3.1 · parsed in 84 ms</div><div class="bd"><dl class="kv"><dt>Title</dt><dd>Shipping API 1.0.0</dd><dt>Operations</dt><dd>14 in 3 tags</dd><dt>Schemas</dt><dd>22 (all <span class="mono">$ref</span> resolved)</dd><dt>Security</dt><dd>OAuth2 client credentials</dd></dl><div class="diffl chg" style="margin-top:8px">▲ 2 warnings — operationId missing on <span class="mono">GET /labels/{id}</span> (generated: getLabelsById); example missing on 3 responses (mock will be generated from schema)</div></div></div>`; }
};
A.route('catalog',(v,args)=>{
  if(args[0]&&APIS.find(a=>a.id===args[0])) return apiDetail(v,APIS.find(a=>a.id===args[0]));
  v.innerHTML = `<div class="page"><div class="bar"><div><h1>API catalog</h1><p class="lead" style="margin:0">Versioned API schemas your tasks can call. Each upload becomes an immutable version.</p></div><div class="grow"></div><input class="t" placeholder="Search APIs and operations…" style="width:240px"><button class="btn pri" id="up">${icon('plus')} Upload schema</button></div>
  <table class="g"><thead><tr><th>API</th><th>Format</th><th>Latest</th><th>Versions</th><th>Operations</th><th>Used by</th><th>Tag</th></tr></thead><tbody>
  ${APIS.map(a=>`<tr class="click" data-id="${a.id}"><td><b>${esc(a.name)}</b></td><td>${a.kind}</td><td><span class="pill">${a.latest}</span></td><td>${a.vers.length}</td><td>${a.ops}</td><td>${a.used} workflows</td><td>${a.tag}</td></tr>`).join('')}</tbody></table></div>`;
  $$('tr.click',v).forEach(r=>r.onclick=()=>A.go('#/catalog/'+r.dataset.id)); $('#up').onclick=A.openUpload;
});
function apiDetail(v,api){
  let tab='Operations', op='getCustomer', cmp=['v4','v3'];
  const OPS = {customers:[['GET','/customers/{id}','getCustomer'],['GET','/customers','listCustomers'],['POST','/customers','createCustomer'],['PUT','/customers/{id}','updateCustomer']],billing:[['GET','/invoices/{id}','getInvoice'],['POST','/invoices','createInvoice']]};
  const draw=()=>{
    v.innerHTML = `<div class="page"><div class="bar"><a href="#/catalog">‹ Catalog</a><h1 style="margin:0 0 0 8px">${esc(api.name)}</h1><span class="pill">${api.latest}</span><span class="mute">${api.kind}</span><div class="grow"></div><button class="btn" id="nv">${icon('up')} Upload new version</button></div>
    <div class="tabs">${['Operations','Versions','Usage'].map(t=>`<button class="${t===tab?'on':''}" data-t="${t}">${t}</button>`).join('')}</div><div id="tb"></div></div>`;
    $$('.tabs button',v).forEach(b=>b.onclick=()=>{tab=b.dataset.t;draw()}); $('#nv').onclick=A.openUpload;
    const tb=$('#tb');
    if(tab==='Operations'){
      tb.innerHTML = `<div class="split2"><div class="card"><div class="hd">customers</div><div>${OPS.customers.map(o=>`<div class="tr ${o[2]===op?'sel':''}" data-o="${o[2]}" style="grid-template-columns:44px 1fr"><span class="chip plain ${o[0]==='GET'?'ok':o[0]==='POST'?'warn':'run'}">${o[0]}</span><span class="mono">${o[1]}</span></div>`).join('')}</div></div>
        <div class="grip in" data-var="--cat-l" data-def="320" data-min="200" data-max="640" title="Drag to resize · double-click to reset"></div><div class="card"><div class="hd"><b>${op}</b><span class="mono mute">GET /customers/{id}</span><span style="margin-left:auto"><button class="btn sm" id="mk">Generate mock</button></span></div><div class="bd"><div class="tabs"><button class="on">Request</button><button>Responses</button><button>Auth</button></div>
        <table class="g"><thead><tr><th>Name</th><th>In</th><th>Type</th><th>Required</th></tr></thead><tbody><tr><td class="mono">id</td><td>path</td><td>string</td><td>yes</td></tr><tr><td class="mono">fields</td><td>query</td><td>string</td><td>no</td></tr><tr><td class="mono">Authorization</td><td>header</td><td>string</td><td>yes</td></tr></tbody></table>
        <h4 style="margin:14px 0 6px">200 response schema</h4><div class="out json">${hl({type:'object',required:['id','name'],properties:{id:{type:'string'},name:{type:'string'},tier:{type:'string',enum:['gold','silver','bronze']},email:{type:'string',format:'email'}}})}</div></div></div></div>`;
      $$('[data-o]',tb).forEach(r=>r.onclick=()=>{op=r.dataset.o;draw()}); $('#mk').onclick=()=>A.modal('Generated mock',`<div class="out json">${hl({id:'C-5501',name:'Initech',tier:'silver',email:'ap@initech.example'})}</div><p class="mute">From schema + examples · seed 1042 · deterministic</p>`);
    } else if(tab==='Versions'){
      tb.innerHTML = `<div class="bar"><span>Compare</span><select class="t" id="a">${api.vers.map(x=>`<option ${x===cmp[1]?'selected':''}>${x}</option>`).join('')}</select><span>→</span><select class="t" id="b">${api.vers.map(x=>`<option ${x===cmp[0]?'selected':''}>${x}</option>`).join('')}</select></div>
      <div class="split2" style="grid-template-columns:var(--ver-l,300px) 14px minmax(0,1fr)"><table class="g"><thead><tr><th>Version</th><th>Uploaded</th><th>State</th></tr></thead><tbody>${api.vers.map((x,i)=>`<tr><td><b>${x}</b></td><td class="mute">${['today','Oct 2','Jun 11','Jan 8'][i]||''}</td><td>${i===0?chip('ok','latest'):i===3?chip('mute','deprecated'):''}</td></tr>`).join('')}</tbody></table>
      <div class="grip in" data-var="--ver-l" data-def="300" data-min="200" data-max="640" title="Drag to resize · double-click to reset"></div><div class="card"><div class="hd">Changes ${cmp[1]} → ${cmp[0]} <span style="margin-left:auto">${chip('bad','1 breaking')} ${chip('ok','3 additive')}</span></div><div class="bd" style="padding:0">
        <div class="diffl del">− GET /customers/{id} · response.customer.fullName removed (required) <b>BREAKING</b></div><div class="diffl add">+ GET /customers/{id} · response.customer.name</div><div class="diffl add">+ GET /customers/{id} · response.customer.tier (optional, enum)</div><div class="diffl chg">~ POST /customers · request.email now format: email</div><div class="diffl add">+ POST /customers/{id}/merge</div></div></div></div>`;
      $('#a').onchange=e=>{cmp[1]=e.target.value;}; $('#b').onchange=e=>{cmp[0]=e.target.value;};
    } else tb.innerHTML = `<table class="g"><thead><tr><th>Workflow</th><th>Task</th><th>Pinned version</th><th>Status</th></tr></thead><tbody><tr><td>Order Sync</td><td>Get customer</td><td><span class="pill">v3</span></td><td>${chip('warn','v4 available')}</td></tr><tr><td>Customer Onboarding</td><td>Create customer</td><td><span class="pill">v4</span></td><td>${chip('ok','current')}</td></tr><tr><td>Support Ticket Triage</td><td>Lookup customer</td><td><span class="pill">v3</span></td><td>${chip('warn','v4 available')}</td></tr></tbody></table>`;
  };
  draw();
}

/* ================= variables ================= */
const VARS = {
  Global:[['company.name','string','Northwind Trading',0,2],['kafka.brokers','string','broker1:9092,broker2:9092',0,3],['crm.key','string','sk_live_9f2a71c0',1,4],['smtp.password','string','p@ss-9981',1,1],['webhook_key','string','whk_77ac3190',1,2]],
  Environment:[['topic','string','orders.created',0,3],['crm.baseUrl','string','https://crm.internal/api',0,4],['batch.size','number','100',0,1],['feature.aiTriage','boolean','true',0,1]],
  'Workflow · Order Sync':[['orderId','string','(set at runtime)',0,5],['retries','number','0',0,2],['customer','json','{ id, name }',0,3]]
};
A.openNewVar = function(){
  A.modal('New variable or property',`<div class="fld"><label>Name</label><input class="t" id="vn" placeholder="e.g. topic or crm.baseUrl"></div><div class="fld"><label>Scope</label><select class="t"><option>Environment (dev)</option><option>Global</option><option>Workflow · Order Sync</option></select></div><div class="fld"><label>Type</label><select class="t"><option>string</option><option>number</option><option>boolean</option><option>json</option></select></div><div class="fld"><label>Value</label><input class="t" id="vv"></div><label><input type="checkbox" id="vs"> Secure — encrypt, mask everywhere, never log</label>`,[{t:'Cancel'},{t:'Create',pri:1,fn:()=>{ if(!$('#vn').value) { toast('Enter a name',1); return false; } toast('Created “'+$('#vn').value+'”'); }}]);
};
A.route('variables',(v)=>{
  let tab='Global'; const shown = new Set();
  const draw=()=>{
    v.innerHTML = `<div class="page"><div class="bar"><div><h1>Variables and properties</h1><p class="lead" style="margin:0">Use them in any field with <span class="mono">\${prop.name}</span>, <span class="mono">\${var.name}</span> or <span class="mono">\${secret.name}</span>.</p></div><div class="grow"></div><button class="btn">Import</button><button class="btn">Export</button><button class="btn pri" id="nv">${icon('plus')} New</button></div>
    <div class="tabs">${Object.keys(VARS).map(t=>`<button class="${t===tab?'on':''}" data-t="${t}">${t}</button>`).join('')}</div>
    <table class="g"><thead><tr><th>Name</th><th>Type</th><th>Value</th><th>Secure</th><th>Used by</th><th></th></tr></thead><tbody>${VARS[tab].map((r,i)=>{ const key=tab+i; const open=shown.has(key); return `<tr><td class="mono"><b>${r[0]}</b></td><td>${r[1]}</td><td class="mono">${r[3]&&!open?'••••••••':esc(r[2])}</td><td>${r[3]?chip('warn','secure'):''}</td><td>${r[4]} tasks</td><td style="text-align:right">${r[3]?`<button class="btn sm" data-rv="${key}">${icon('eye')} ${open?'Hide':'Reveal'}</button> `:''}<button class="btn sm" data-ed>Edit</button></td></tr>`; }).join('')}</tbody></table>
    <p class="mute" style="margin-top:10px">${icon('shield')} Secure values are encrypted at rest, masked in the UI, logs, exports and version diffs. Revealing one writes an audit entry.</p></div>`;
    $$('.tabs button',v).forEach(b=>b.onclick=()=>{tab=b.dataset.t;draw()}); $('#nv').onclick=A.openNewVar;
    $$('[data-rv]',v).forEach(b=>b.onclick=()=>{ const k=b.dataset.rv; if(shown.has(k)){shown.delete(k);draw();return;}
      A.modal('Reveal secure value?',`<p>You are about to reveal a secure value. This is recorded in the audit log with your name and the time.</p><p class="mute">It will be hidden again after 10 seconds.</p>`,[{t:'Cancel'},{t:'Reveal for 10 s',pri:1,fn:()=>{ shown.add(k); draw(); setTimeout(()=>{shown.delete(k); if(location.hash==='#/variables') draw();},10000); toast('Reveal recorded in audit log'); }}]); });
    $$('[data-ed]',v).forEach(b=>b.onclick=A.openNewVar);
  }; draw();
});

/* ================= connections ================= */
A.route('connections',(v)=>{
  const C=[['crm_prod','HTTP / OAuth2','CRM API','prod','ok','2 min ago'],['crm_test','HTTP / OAuth2','CRM API','test','ok','1 h ago'],['kafka_main','Kafka','broker1:9092, broker2:9092','prod','ok','5 min ago'],['pg_erp','PostgreSQL','erp-db:5432/erp','prod','warn','yesterday'],['rabbit_ops','RabbitMQ','amqp://mq:5672','dev','mute','never'],['ollama_local','AI · OpenAI-compatible','http://ollama:11434 · llama3.1','dev','ok','10 min ago']];
  v.innerHTML = `<div class="page"><div class="bar"><div><h1>Connections</h1><p class="lead" style="margin:0">Reusable credentials and endpoints. Secrets are stored as secure values.</p></div><div class="grow"></div><button class="btn pri" id="nc">${icon('plus')} New connection</button></div>
  <table class="g"><thead><tr><th>Name</th><th>Type</th><th>Target</th><th>Env</th><th>Last test</th><th></th></tr></thead><tbody>${C.map((c,i)=>`<tr><td class="mono"><b>${c[0]}</b></td><td>${c[1]}</td><td class="mute">${c[2]}</td><td>${c[3]}</td><td>${chip(c[4],c[4]==='ok'?'connected':c[4]==='warn'?'slow (2.1 s)':'not tested')} <span class="mute">${c[5]}</span></td><td style="text-align:right"><button class="btn sm" data-t="${i}">Test connection</button></td></tr>`).join('')}</tbody></table></div>`;
  $$('[data-t]',v).forEach(b=>b.onclick=()=>{ b.textContent='Testing…'; setTimeout(()=>{b.textContent='Test connection';toast('Connection OK · 84 ms');},700); }); $('#nc').onclick=()=>A.modal('New connection',`<div class="fld"><label>Type</label><select class="t"><option>HTTP / OAuth2</option><option>Kafka</option><option>PostgreSQL</option><option>AI · OpenAI-compatible (local)</option></select></div><div class="fld"><label>Name</label><input class="t"></div><div class="fld"><label>Endpoint</label><input class="t" value="\${prop.crm.baseUrl}"></div><div class="fld"><label>Client secret</label><input class="t" type="password" value="supersecret"></div>`,[{t:'Cancel'},{t:'Save',pri:1,fn:()=>toast('Connection saved')}]);
});

/* ================= deployments & versions ================= */
A.openPublish = function(){
  A.modal('Publish version 13',`<p style="margin-top:0">Publishing creates an immutable version. Drafts can keep changing.</p>
    <div class="card" style="margin-bottom:12px"><div class="bd" style="padding:0"><div class="diffl chg">~ Kafka publish · topic: <span class="mono">orders.created</span> → <span class="mono">\${prop.topic | var.topic}</span></div><div class="diffl add">+ Task “Alert on failure” in catch lane</div><div class="diffl add">+ Edge Publish order → Alert on failure (on error)</div><div class="diffl del">− Task “Log to console”</div></div></div>
    <div class="fld"><label>Change note</label><textarea class="t" rows="2">Use property for topic and add failure alert</textarea></div><div class="fld"><label>Label (optional)</label><input class="t" placeholder="e.g. 2.1.0"></div>`,[{t:'Cancel'},{t:'Publish v13',pri:1,fn:()=>toast('Published v13')}]);
};
A.openDeploy = function(){
  A.modal('Deploy Order Sync',`<div style="display:flex;gap:10px;margin-bottom:12px"><div class="fld" style="flex:1"><label>Version</label><select class="t"><option>v13 (published just now)</option><option>v12</option></select></div><div class="fld" style="flex:1"><label>Environment</label><select class="t"><option>prod</option><option>test</option></select></div></div>
    <b>Pre-flight checks</b><ul class="pf"><li>${chip('ok','pass')} All <span class="mono">\${}</span> references resolve in prod</li><li>${chip('ok','pass')} Connections available: crm_prod, kafka_main</li><li>${chip('ok','pass')} Pinned API versions exist: CRM API v3</li><li>${chip('bad','fail')} <span><span class="mono">prop.topic</span> is not defined in <b>prod</b> <a href="#/variables" id="fx">Fix in variables</a></span></li><li>${chip('warn','warn')} “Get customer” has mock data enabled — mocks are blocked in prod</li><li>${chip('ok','pass')} Camel route bundle compiled (3 Camel-backed tasks)</li></ul>`,[{t:'Cancel'},{t:'Deploy',pri:1,fn:()=>{toast('Fix the failing checks before deploying',1);return false;}}]);
  const fx=$('#fx'); if(fx) fx.onclick=()=>A.closeModal();
};
A.route('deployments',(v)=>{
  let tab='Environments';
  const draw=()=>{
    v.innerHTML = `<div class="page"><div class="bar"><div><h1>Deployments</h1><p class="lead" style="margin:0">Which version of each workflow runs in each environment.</p></div><div class="grow"></div><button class="btn pri" id="dp">${icon('rocket')} Deploy…</button></div>
    <div class="tabs">${['Environments','Versions · Order Sync','History'].map(t=>`<button class="${t===tab?'on':''}" data-t="${t}">${t}</button>`).join('')}</div><div id="tb"></div></div>`;
    $$('.tabs button',v).forEach(b=>b.onclick=()=>{tab=b.dataset.t;draw()}); $('#dp').onclick=A.openDeploy; const tb=$('#tb');
    if(tab==='Environments') tb.innerHTML = `<table class="g mx"><thead><tr><th>Workflow</th><th>dev</th><th>test</th><th>prod</th><th>Draft</th></tr></thead><tbody>
      ${[['Order Sync','v13','v12','v12','v13 · unpublished changes'],['Customer Onboarding','v7','v7','v6','—'],['Stock Level Alerts','v21','v21','v21','—'],['Invoice to ERP','v4','—','—','v5 draft'],['Support Ticket Triage','v3','v3','—','—']].map(r=>`<tr><td><b>${r[0]}</b></td>${r.slice(1,4).map(x=>`<td>${x==='—'?'<span class="mute">not deployed</span>':`<span class="pill">${x}</span> ${chip('ok','active')}`}</td>`).join('')}<td class="mute">${r[4]}</td></tr>`).join('')}</tbody></table>`;
    else if(tab.startsWith('Versions')) tb.innerHTML = `<div class="split2" style="grid-template-columns:var(--dep-l,420px) 14px minmax(0,1fr)"><table class="g"><thead><tr><th>Version</th><th>Note</th><th>By</th><th></th></tr></thead><tbody>
      ${[['v13','Draft — topic from property, failure alert','Dana R.','draft'],['v12','Add Kafka audit','Dana R.','prod'],['v11','Loop over order items','Priya N.','test'],['v10','XML webhook support','Dana R.',''],['v9','Initial CRM lookup','Luis M.','']].map((r,i)=>`<tr class="${i===0?'sel':''}"><td><b>${r[0]}</b> ${r[3]==='draft'?chip('warn','draft'):r[3]?chip('ok',r[3]):''}</td><td>${r[1]}</td><td>${r[2]}</td><td><button class="btn sm">Restore</button></td></tr>`).join('')}</tbody></table>
      <div class="grip in" data-var="--dep-l" data-def="420" data-min="260" data-max="800" title="Drag to resize · double-click to reset"></div><div class="card"><div class="hd">v12 → v13 · graph diff <span class="chip ok" style="margin-left:auto">hash 9c41…e7</span></div><div class="bd" style="padding:0"><div class="diffl chg">~ Publish order (kafka.produce) · topic</div><div class="diffl add">+ node Alert on failure (api.http)</div><div class="diffl add">+ edge k1 → h1 · on error</div><div class="diffl del">− node Log to console</div><div class="diffl chg">~ Total &gt; 1000? · script condition</div></div></div></div>`;
    else tb.innerHTML = `<table class="g"><thead><tr><th>When</th><th>Workflow</th><th>Version</th><th>Env</th><th>By</th><th>Result</th><th></th></tr></thead><tbody>${[['Today 11:42','Order Sync','v12','prod','Dana R.','ok'],['Today 09:10','Stock Level Alerts','v21','prod','Priya N.','ok'],['Yesterday','Order Sync','v11','prod','Dana R.','rolled back'],['Yesterday','Customer Onboarding','v6','prod','Luis M.','ok']].map((r,i)=>`<tr><td>${r[0]}</td><td>${r[1]}</td><td><span class="pill">${r[2]}</span></td><td>${r[3]}</td><td>${r[4]}</td><td>${chip(r[5]==='ok'?'ok':'warn',r[5]==='ok'?'active':r[5])}</td><td style="text-align:right">${i===0?'<button class="btn sm bad" data-rb>Roll back to v11</button>':''}</td></tr>`).join('')}</tbody></table>`;
    const rb=$('[data-rb]',v); if(rb) rb.onclick=()=>A.modal('Roll back Order Sync in prod?',`<p>v11 becomes active. In-flight executions finish on v12; new triggers go to v11.</p>`,[{t:'Cancel'},{t:'Roll back',bad:1,fn:()=>toast('Rolled back to v11 — no executions dropped')}]);
  }; draw();
});

/* ================= admin ================= */
A.route('admin',(v)=>{
  v.innerHTML = `<div class="page"><h1>Admin</h1><p class="lead">Users, roles and the audit trail.</p><div class="split2" style="grid-template-columns:var(--adm-l,520px) 14px minmax(0,1fr)">
  <div><h4 style="margin:0 0 8px">Users</h4><table class="g"><thead><tr><th>User</th><th>Role</th><th>Sign-in</th></tr></thead><tbody><tr><td>Dana R.</td><td>Developer</td><td>Keycloak (local)</td></tr><tr><td>Priya N.</td><td>Developer</td><td>Keycloak (local)</td></tr><tr><td>Luis M.</td><td>Operator</td><td>Local account</td></tr><tr><td>Ops viewer</td><td>Viewer</td><td>API token</td></tr></tbody></table></div><div class="grip in" data-var="--adm-l" data-def="520" data-min="260" data-max="900" title="Drag to resize · double-click to reset"></div>
  <div><h4 style="margin:0 0 8px">Audit log</h4><table class="g"><thead><tr><th>When</th><th>Who</th><th>Action</th></tr></thead><tbody><tr><td>11:42</td><td>Dana R.</td><td>Deployed Order Sync v12 → prod</td></tr><tr><td>11:20</td><td>Dana R.</td><td>Revealed secure value <span class="mono">crm.key</span></td></tr><tr><td>10:05</td><td>Priya N.</td><td>Uploaded CRM API v4</td></tr><tr><td>09:10</td><td>Priya N.</td><td>Deployed Stock Level Alerts v21 → prod</td></tr></tbody></table></div></div>
  <h4 style="margin:18px 0 8px">Platform (single node)</h4><div class="stat"><div><b>${chip('ok','up')}</b><span>Engine</span></div><div><b>${chip('ok','up')}</b><span>Camel runtime</span></div><div><b>${chip('ok','up')}</b><span>Local LLM (Ollama)</span></div><div><b>Offline</b><span>air-gapped mode</span></div></div></div>`;
});
})();
