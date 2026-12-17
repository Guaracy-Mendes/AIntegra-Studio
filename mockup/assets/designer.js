/* AIntegra mockup — workflow list + diagram designer */
'use strict';
(function(){
const {$,$$,esc,icon,typeOf,toast} = A;

/* ---------- context used for ${} previews ---------- */
A.CTX = {
  prop:{ topic:'orders.created', crm:{ baseUrl:'https://crm.internal/api' }, customer:{ id:'C-1042', name:'Acme Ltd' } },
  var:{ orderId:'SO-88121', retries:0 },
  secret:{ crm:{ key:'sk_live_9f2a' }, webhook_key:'whk_77ac' },
  body:{ customerId:'C-1042', total:1280.5, currency:'EUR', items:[{sku:'A-1',qty:2},{sku:'B-7',qty:1}] },
  header:{ 'content-type':'application/xml' }, env:{ NAME:'dev' }, item:{ sku:'A-1', qty:2, customerId:'C-1042' }
};
const AC_ITEMS = [
  ['prop.topic','orders.created','property'],['prop.crm.baseUrl','https://crm.internal/api','property'],['prop.customer.id','C-1042','property'],['prop.customer.name','Acme Ltd','property'],
  ['var.orderId','SO-88121','variable'],['var.retries','0','variable'],
  ['secret.crm.key','••••••','secure'],['secret.webhook_key','••••••','secure'],
  ['task.f1.output.body','{…}','task output'],['task.c1.output.customer','{…}','task output'],
  ['body.customerId','C-1042','envelope'],['body.total','1280.5','envelope'],['body.items','[2 items]','envelope'],['header.content-type','application/xml','envelope'],
  ['item.sku','A-1','loop item'],['item.customerId','C-1042','loop item'],['env.NAME','dev','environment']
];
function lookup(path){
  const parts = path.replace(/\[(\d+)\]/g,'.$1').split('.'); let o = A.CTX;
  for(const p of parts){ if(o==null || typeof o!=='object' || !(p in o)) return undefined; o = o[p]; }
  return o;
}
A.resolve = function(str){
  const refs=[]; let secure=false;
  const text = String(str).replace(/\$\{([^}]*)\}/g,(m,expr)=>{
    for(const alt of expr.split('|').map(s=>s.trim())){
      if(/^'.*'$|^".*"$/.test(alt)){ refs.push({alt,src:'literal'}); return alt.slice(1,-1); }
      const v = lookup(alt);
      if(v!==undefined){ const sec = alt.startsWith('secret.'); if(sec) secure=true; refs.push({alt,src:alt}); return sec?'••••••':(typeof v==='object'?JSON.stringify(v):String(v)); }
    }
    refs.push({alt:expr,src:null}); return '⚠unresolved';
  });
  return {text, refs, secure, bad: refs.some(r=>!r.src)};
};

/* ---------- expression-aware field ---------- */
let efSeq = 0;
A.efield = function(key,label,val,o={}){
  const id = 'ef'+(++efSeq); const v = val==null?'':val;
  const isScript = /^\{\{[\s\S]*\}\}$/.test(v);
  let ctl;
  if(o.type==='select') ctl = `<select class="t" data-k="${key}">${o.options.map(x=>`<option ${x===v?'selected':''}>${esc(x)}</option>`).join('')}</select>`;
  else if(o.type==='area'||isScript) ctl = `<textarea class="t" rows="${isScript?3:4}" data-k="${key}" spellcheck="false">${esc(v)}</textarea>`;
  else ctl = `<input class="t" data-k="${key}" value="${esc(v)}" spellcheck="false" autocomplete="off">`;
  const modes = o.type==='select' ? '' : `<span class="modes"><button data-m="lit" title="Literal text" class="${!isScript&&!/\$\{/.test(v)?'on':''}">Aa</button><button data-m="ref" title="Reference property / variable" class="${/\$\{/.test(v)&&!isScript?'on':''}">\${}</button><button data-m="js" title="Inline script" class="${isScript?'on':''}">ƒ</button></span>`;
  return `<div class="ef" id="${id}"><label>${label}${o.hint?` <span class="mute">· ${esc(o.hint)}</span>`:''}${modes}</label>${ctl}<div class="prev"></div></div>`;
};
A.wireFields = function(root,onChange){
  $$('.ef',root).forEach(ef=>{
    const inp = $('[data-k]',ef); if(!inp) return; const prev = $('.prev',ef);
    let ac=null;
    const preview = () => {
      const v = inp.value;
      if(/^\{\{[\s\S]*\}\}$/.test(v)){ prev.innerHTML = `<span>ƒ inline script → </span><em>${esc(String(evalInline(v)))}</em>`; return; }
      if(!/\$\{/.test(v)){ prev.innerHTML=''; return; }
      const r = A.resolve(v);
      prev.innerHTML = r.bad ? `<span class="warn-t">⚠ unresolved reference — <a href="#" data-mk>create it</a></span>` : `<span>→</span><em>${esc(r.text)}</em>${r.secure?'<span class="sec">secure · masked</span>':''}<span>${esc(r.refs.map(x=>x.src).join(', '))}</span>`;
      const mk=$('[data-mk]',prev); if(mk) mk.onclick = e=>{e.preventDefault(); A.openNewVar&&A.openNewVar();};
    };
    const closeAc = () => { if(ac){ac.remove();ac=null;} };
    const openAc = () => {
      const pos = inp.selectionStart, before = inp.value.slice(0,pos), s = before.lastIndexOf('${');
      if(s<0 || before.indexOf('}',s)>=0){ closeAc(); return; }
      const q = before.slice(s+2).split('|').pop().trim().toLowerCase();
      const items = AC_ITEMS.filter(x=>x[0].toLowerCase().includes(q));
      closeAc(); ac = document.createElement('div'); ac.className='ac';
      let lastG='';
      ac.innerHTML = items.map(x=>{ const h = x[2]!==lastG ? `<h6>${x[2]}</h6>` : ''; lastG=x[2]; return `${h}<div data-p="${x[0]}">${x[0]}<small>${esc(x[1])}</small></div>`; }).join('') + (q && !items.some(x=>x[0]===q) ? `<div data-new="1">＋ create variable “${esc(q)}”</div>` : '') || '<div>No match</div>';
      ef.append(ac);
      ac.onmousedown = e => {
        e.preventDefault(); const d = e.target.closest('div'); if(!d) return;
        if(d.dataset.new){ closeAc(); A.openNewVar&&A.openNewVar(); return; }
        if(!d.dataset.p) return;
        const segStart = Math.max(before.lastIndexOf('|'), s+1) ; const base = before.slice(0, segStart===s+1? s+2 : segStart+1);
        const after = inp.value.slice(pos); const close = after.trim().startsWith('}')?'':'}';
        inp.value = base + (segStart===s+1?'':' ') + d.dataset.p + close + after.replace(/^\s*/,'');
        closeAc(); inp.dispatchEvent(new Event('input',{bubbles:true})); inp.focus();
      };
    };
    inp.addEventListener('input',()=>{ preview(); if(inp.tagName!=='SELECT') openAc(); onChange&&onChange(inp.dataset.k,inp.value); });
    inp.addEventListener('blur',()=>setTimeout(closeAc,120));
    inp.addEventListener('keydown',e=>{ if(e.key==='Escape') closeAc(); });
    $$('.modes button',ef).forEach(b=>b.onclick=e=>{ e.preventDefault();
      const m=b.dataset.m; let v=inp.value;
      if(m==='js' && !/^\{\{/.test(v)) v = '{{ '+(v.replace(/\$\{([^}|]*).*\}/,'$1')||'body.total * 1.2')+' }}';
      if(m==='ref' && !/\$\{/.test(v)) v = '${}';
      if(m==='lit') v = v.replace(/^\{\{\s*|\s*\}\}$/g,'').replace(/\$\{([^}]*)\}/g,'$1');
      inp.value=v; inp.dispatchEvent(new Event('input',{bubbles:true}));
      $$('.modes button',ef).forEach(x=>x.classList.toggle('on',x===b));
      if(m==='ref'){ inp.focus(); const i=v.indexOf('${')+2; inp.setSelectionRange(i,i); openAc(); }
    });
    preview();
  });
};
function evalInline(v){ try{ const body=A.CTX.body, props=A.CTX.prop, vars=A.CTX.var; return Function('body','props','vars','"use strict";return ('+v.replace(/^\{\{|\}\}$/g,'')+')')(body,props,vars); }catch(e){ return 'error: '+e.message; } }

/* ---------- workflow model ---------- */
function freshWf(){
  const N=(id,type,label,sub,x,y,extra={})=>Object.assign({id,type,label,sub,x,y,cfg:{},badges:[]},extra);
  return {
    id:'wf_order_sync', name:'Order Sync', nodes:[
      N('t1','trigger.webhook','Webhook','POST /orders',40,230,{cfg:{path:'/orders',method:'POST',auth:'HMAC signature',secret:'${secret.webhook_key}',mode:'Sync — respond at end'},badges:['sync']}),
      N('f1','data.format','XML → JSON','Format adapter (auto)',270,230,{cfg:{direction:'to_json',format:'XML',hints:'items.item → array'}}),
      N('loop1','flow.loop','Loop · items','for each ${body.items}',470,50,{cont:1,w:470,h:160,children:['c1','m1'],cfg:{collection:'${body.items}',item:'item',mode:'For each',max:'1000',conc:'4'}}),
      N('c1','api.catalog','Get customer','CRM API v3 · getCustomer',490,100,{cfg:{api:'CRM API',version:'v3 (pinned)',operation:'getCustomer',connection:'crm_prod',exec:'Wait for result'},badges:['mock','retry']}),
      N('m1','data.map','Map order line','Map',720,100,{cfg:{lang:'Visual mapping'}}),
      N('d1','flow.decision','Total > 1000?','Decision',1010,100,{cfg:{cond:'{{ body.total > 1000 }}',lang:'JavaScript'}}),
      N('r2','flow.respond','202 Accepted','Respond',1260,100,{cfg:{status:'202',body:'{"status":"queued"}'},badges:[]}),
      N('try1','flow.try','Try / Catch / Finally','Error scope',470,270,{cont:1,w:750,h:190,lanes:['try','catch','finally'],children:['k1','h1','l1'],cfg:{}}),
      N('k1','kafka.produce','Publish order','topic ${prop.topic | var.topic}',495,350,{cfg:{connection:'kafka_main',topic:'${prop.topic | var.topic}',key:'${prop.customer.id}',payload:'${body}',acks:'all',headers:'{"x-order":"${var.orderId}"}'},badges:['async']}),
      N('h1','api.http','Alert on failure','POST ${prop.crm.baseUrl}/alerts',745,350,{cfg:{method:'POST',url:'${prop.crm.baseUrl}/alerts',headers:'{"Authorization":"Bearer ${secret.crm.key}"}',body:'{{ ({order: vars.orderId, error: error.message}) }}',timeout:'10000'}}),
      N('l1','data.setprop','Audit log','Set property',995,350,{cfg:{name:'audit',value:'${var.orderId}'}}),
      N('r1','flow.respond','200 OK','Respond',1270,350,{cfg:{status:'200',body:'{"orderId":"${var.orderId}"}'}})
    ],
    edges:[['t1','f1'],['f1','loop1'],['loop1','d1'],['c1','m1'],['d1','k1','true'],['d1','r2','false'],['k1','h1','on error','err'],['k1','l1','finally','fin'],['h1','l1','','fin'],['l1','r1']]
  };
}
A.wfModel = freshWf();

/* ---------- workflows list ---------- */
A.route('workflows',(v)=>{
  const rows = [
    ['wf_order_sync','Order Sync','webhook','v12','prod, test','ok','2 min ago','Dana R.'],
    ['wf_onboard','Customer Onboarding','schedule','v7','test','ok','1 h ago','Priya N.'],
    ['wf_stock','Stock Level Alerts','kafka consumer','v21','prod','warn','yesterday','Dana R.'],
    ['wf_invoice','Invoice to ERP','rabbitmq consumer','v4','dev','mute','3 d ago','Luis M.'],
    ['wf_support','Support Ticket Triage (AI Agent)','webhook','v3','dev, test','ok','4 d ago','Priya N.']
  ];
  v.innerHTML = `<div class="page"><div class="bar"><div><h1>Workflows</h1><p class="lead" style="margin:0">Design, version and deploy integrations. Every task is an agent that reads and writes JSON.</p></div><div class="grow"></div><input class="t" placeholder="Search workflows…" style="width:220px"><button class="btn pri" id="nw">${icon('plus')} New workflow</button></div>
  <div class="stat"><div><b>5</b><span>workflows</span></div><div><b>3</b><span>deployed to prod</span></div><div><b>1</b><span>draft with changes</span></div></div>
  <table class="g"><thead><tr><th>Name</th><th>Trigger</th><th>Latest version</th><th>Deployed to</th><th>Health</th><th>Edited</th><th>By</th></tr></thead><tbody>
  ${rows.map(r=>`<tr class="click" data-id="${r[0]}"><td><b>${esc(r[1])}</b></td><td>${r[2]}</td><td><span class="pill">${r[3]}</span></td><td>${r[4]}</td><td>${A.chip(r[5],r[5]==='ok'?'healthy':r[5]==='warn'?'errors in last hour':'not deployed')}</td><td class="mute">${r[6]}</td><td>${r[7]}</td></tr>`).join('')}
  </tbody></table></div>`;
  $$('tr.click',v).forEach(tr=>tr.onclick=()=>A.go('#/designer/'+tr.dataset.id));
  $('#nw').onclick=()=>A.modal('New workflow',`<div class="fld"><label>Name</label><input class="t" value="Untitled workflow"></div><div class="fld"><label>First step</label><select class="t"><option>Webhook</option><option>Schedule</option><option>Kafka consumer</option><option>Manual</option></select></div>`,[{t:'Cancel'},{t:'Create and open',pri:1,fn:()=>{A.go('#/designer/wf_order_sync');toast('Workflow created')}}]);
});

/* ---------- canvas ---------- */
const NW=184, NH=58;
const geom = n => n.cont ? {x:n.x,y:n.y,w:n.w,h:n.h} : {x:n.x,y:n.y,w:NW,h:NH};
A.renderCanvas = function(host, wf, o={}){
  const ro = !!o.readonly, st = o.status||{};
  host.innerHTML = `<div class="world" id="world"></div><div class="mm" id="mm"></div>${o.noZoom?'':`<div class="zoomc"><button class="btn sm" data-z="in" aria-label="Zoom in">+</button><button class="btn sm" data-z="out" aria-label="Zoom out">−</button><button class="btn sm" data-z="fit">Fit</button></div>`}`;
  const world = $('#world',host);
  const T = o.view || (A._view = A._view || {x:20,y:10,k:.82}); if(o.view===undefined) A._view = T;
  let sel = o.selected || null;
  const nodeById = id => wf.nodes.find(n=>n.id===id);
  function badges(n){ return (n.badges||[]).length ? `<div class="bdg">${n.badges.map(b=>`<i class="${b}">${({sync:'SYNC',async:'ASYNC',mock:'MOCK',retry:'RETRY ×3',warn:'!',err:'ERR'})[b]||b}</i>`).join('')}</div>` : ''; }
  function draw(){
    const conts = wf.nodes.filter(n=>n.cont), nodes = wf.nodes.filter(n=>!n.cont);
    let h = '';
    conts.forEach(n=>{
      const t=typeOf(n.type), s=st[n.id];
      h += `<div class="cont ${sel===n.id?'sel':''} ${s?'st-'+s:''}" data-id="${n.id}" style="left:${n.x}px;top:${n.y}px;width:${n.w}px;height:${n.h}px">
        <div class="ch" style="color:var(${A.CAT[t.cat]})">${icon(t.ic)} ${esc(n.label)} <span class="mute" style="font-weight:400">${esc(n.sub)}</span></div>
        ${(n.lanes||[]).map((l,i)=>`<div class="lane" style="left:${i*(n.w/n.lanes.length)}px;${i===0?'border-left:0':''}"><span>${l.toUpperCase()==='TRY'?'try':l}</span></div>`).join('')}</div>`;
    });
    h += '<svg class="edges" id="edges"></svg>';
    nodes.forEach(n=>{
      const t=typeOf(n.type), s=st[n.id];
      h += `<div class="node ${sel===n.id?'sel':''} ${s?'st-'+s:''}" data-id="${n.id}" style="left:${n.x}px;top:${n.y}px" tabindex="0">
        <span class="band" style="background:var(${A.CAT[t.cat]})"></span><span class="ic" style="background:var(${A.CAT[t.cat]})">${icon(t.ic)}</span>
        <span class="tx"><b>${esc(n.label)}</b><small>${esc(n.sub)}</small></span>${badges(n)}
        <i class="port l"></i><i class="port r" data-port="${n.id}"></i></div>`;
    });
    world.innerHTML = h; world.style.transform = `translate(${T.x}px,${T.y}px) scale(${T.k})`;
    edges(); minimap();
  }
  function edges(){
    const svg = $('#edges',host); if(!svg) return;
    let h='';
    wf.edges.forEach(([a,b,l,k])=>{
      const na=nodeById(a), nb=nodeById(b); if(!na||!nb) return;
      const ga=geom(na), gb=geom(nb), x1=ga.x+ga.w, y1=ga.y+ga.h/2, x2=gb.x, y2=gb.y+gb.h/2, dx=Math.max(40,Math.abs(x2-x1)/2);
      const back = x2 < x1+40, ym = (y1+y2)/2;
      const dd = back ? `M${x1} ${y1}H${x1+24}V${ym}H${x2-24}V${y2}H${x2}` : `M${x1} ${y1}C${x1+dx} ${y1} ${x2-dx} ${y2} ${x2} ${y2}`;
      h += `<path class="edge ${k||''} ${sel&&(a===sel||b===sel)?'on':''}" d="${dd}"/>`;
      h += `<path d="M${x2-7} ${y2-4}L${x2} ${y2}L${x2-7} ${y2+4}" fill="none" stroke="#7F90A8" stroke-width="1.8"/>`;
      if(l) h += `<text class="edgelbl" x="${back?x2-24:(x1+x2)/2}" y="${back?ym-6:(y1+y2)/2-6}" text-anchor="${back?'start':'middle'}">${esc(l)}</text>`;
    });
    svg.innerHTML = h;
  }
  function minimap(){
    const mm=$('#mm',host); if(!mm) return;
    const xs=wf.nodes.map(n=>geom(n)), minx=Math.min(...xs.map(g=>g.x)), maxx=Math.max(...xs.map(g=>g.x+g.w)), miny=Math.min(...xs.map(g=>g.y)), maxy=Math.max(...xs.map(g=>g.y+g.h));
    const sc=Math.min(166/(maxx-minx),92/(maxy-miny));
    mm.innerHTML = wf.nodes.map(n=>{const g=geom(n);return `<i style="left:${2+(g.x-minx)*sc}px;top:${2+(g.y-miny)*sc}px;width:${g.w*sc}px;height:${g.h*sc}px;${n.cont?'opacity:.35':''}"></i>`}).join('') +
      `<b style="left:${2+(-T.x/T.k-minx)*sc}px;top:${2+(-T.y/T.k-miny)*sc}px;width:${host.clientWidth/T.k*sc}px;height:${host.clientHeight/T.k*sc}px"></b>`;
  }
  const apply = () => { world.style.transform=`translate(${T.x}px,${T.y}px) scale(${T.k})`; minimap(); };
  const fit = () => { const xs=wf.nodes.map(geom), maxx=Math.max(...xs.map(g=>g.x+g.w))+30, maxy=Math.max(...xs.map(g=>g.y+g.h))+30; T.k=Math.min(1,host.clientWidth/maxx,host.clientHeight/maxy); T.x=10; T.y=10; apply(); };
  draw();
  if(o.fit!==false) requestAnimationFrame(fit);
  const ctl = { redraw:draw, select(id){sel=id;draw();}, fit };
  host.onwheel = e => { e.preventDefault(); const f=e.deltaY<0?1.1:.9; const r=host.getBoundingClientRect(), mx=e.clientX-r.left, my=e.clientY-r.top; const nk=Math.min(2,Math.max(.3,T.k*f)); T.x=mx-(mx-T.x)*nk/T.k; T.y=my-(my-T.y)*nk/T.k; T.k=nk; apply(); };
  host.onclick = e => { const z=e.target.closest('[data-z]'); if(!z) return; if(z.dataset.z==='fit') fit(); else { T.k=Math.min(2,Math.max(.3,T.k*(z.dataset.z==='in'?1.2:.83))); apply(); } };
  host.onmousedown = e => {
    if(e.target.closest('[data-z],.mm')) return;
    const port = e.target.closest('[data-port]'), nodeEl = e.target.closest('.node'), contEl = e.target.closest('.cont');
    const wp = ev => { const r=host.getBoundingClientRect(); return {x:(ev.clientX-r.left-T.x)/T.k, y:(ev.clientY-r.top-T.y)/T.k}; };
    if(port && !ro){ // draw new edge
      const from = nodeById(port.dataset.port), g=geom(from); const tmp=document.createElementNS('http://www.w3.org/2000/svg','path'); tmp.setAttribute('class','edge on'); $('#edges',host).append(tmp);
      const mv = ev => { const p=wp(ev); tmp.setAttribute('d',`M${g.x+g.w} ${g.y+g.h/2}L${p.x} ${p.y}`); };
      const up = ev => { document.removeEventListener('mousemove',mv); document.removeEventListener('mouseup',up); const t=document.elementFromPoint(ev.clientX,ev.clientY); const tn=t&&t.closest('.node,.cont'); tmp.remove();
        if(tn && tn.dataset.id!==from.id && !wf.edges.some(x=>x[0]===from.id&&x[1]===tn.dataset.id)){ o.snapshot&&o.snapshot(); wf.edges.push([from.id,tn.dataset.id]); edges(); o.onChange&&o.onChange(); toast('Connected'); } };
      document.addEventListener('mousemove',mv); document.addEventListener('mouseup',up); e.preventDefault(); return;
    }
    const el = nodeEl || contEl;
    if(el){
      const n = nodeById(el.dataset.id); const start=wp(e); const orig={x:n.x,y:n.y}; const kids=(n.children||[]).map(id=>nodeById(id)).filter(Boolean).map(c=>({c,x:c.x,y:c.y})); let moved=false;
      const mv = ev => { const p=wp(ev), dx=p.x-start.x, dy=p.y-start.y; if(!moved&&Math.abs(dx)+Math.abs(dy)<4) return; if(!moved){ moved=true; if(!ro) o.snapshot&&o.snapshot(); } if(ro) return;
        n.x=orig.x+dx; n.y=orig.y+dy; el.style.left=n.x+'px'; el.style.top=n.y+'px';
        kids.forEach(k=>{k.c.x=k.x+dx;k.c.y=k.y+dy;const ke=$(`[data-id="${k.c.id}"]`,world);if(ke){ke.style.left=k.c.x+'px';ke.style.top=k.c.y+'px';}}); edges(); minimap(); };
      const up = () => { document.removeEventListener('mousemove',mv); document.removeEventListener('mouseup',up); if(!moved||ro){ sel=n.id; draw(); o.onSelect&&o.onSelect(n); const tt=Date.now(); if(ctl._last&&ctl._last.id===n.id&&tt-ctl._last.t<450){ ctl._last=null; o.onOpen&&o.onOpen(n); } else ctl._last={id:n.id,t:tt}; } else o.onChange&&o.onChange(); };
      document.addEventListener('mousemove',mv); document.addEventListener('mouseup',up); e.preventDefault(); return;
    }
    // pan
    host.classList.add('panning'); const sx=e.clientX, sy=e.clientY, ox=T.x, oy=T.y; let moved=false;
    const mv = ev => { moved=true; T.x=ox+ev.clientX-sx; T.y=oy+ev.clientY-sy; apply(); };
    const up = () => { document.removeEventListener('mousemove',mv); document.removeEventListener('mouseup',up); host.classList.remove('panning'); if(!moved){ sel=null; draw(); o.onSelect&&o.onSelect(null); } };
    document.addEventListener('mousemove',mv); document.addEventListener('mouseup',up);
  };
  host.ondblclick = e => { const el=e.target.closest('.node,.cont'); if(el && o.onOpen) o.onOpen(nodeById(el.dataset.id)); };
  host.ondragover = e => { if(!ro){ e.preventDefault(); } };
  host.ondrop = e => { if(ro) return; e.preventDefault(); const id=e.dataTransfer.getData('text/plain'); if(!id) return; const r=host.getBoundingClientRect(); o.onDrop&&o.onDrop(id,(e.clientX-r.left-T.x)/T.k,(e.clientY-r.top-T.y)/T.k); };
  return ctl;
};

/* ---------- designer view ---------- */
A.route('designer',(v,args)=>{
  const wf = A.wfModel; const view = A._view = {x:20,y:10,k:.82};
  let selected = args[1]||null, tab = args[2]||'Config', mode = 'diagram', winOpen = !!args[1], winNode = args[1]||null; const undo=[], redo=[];
  /* ---- floating task window ---- */
  const win = document.createElement('div'); win.className='win cfg hide'; win.id='cfg'; win.setAttribute('role','dialog'); win.setAttribute('aria-label','Task configuration'); document.body.append(win);
  const wm = A.makeWin(win,'cfg',{x:Math.max(20,innerWidth-500), y:110, w:460, h:Math.min(680,innerHeight-150)});
  const onKey = e => { if(e.key==='Escape' && winOpen && !/INPUT|TEXTAREA|SELECT/.test(document.activeElement.tagName)){ winOpen=false; renderCfg(); } };
  document.addEventListener('keydown',onKey);
  A.cleanup.push(()=>{ wm.destroy(); win.remove(); document.removeEventListener('keydown',onKey); });
  function pick(n){ if(n){ selected=n.id; if(winOpen){ winNode=n.id; tab='Config'; renderCfg(); } } else { selected=null; } }
  function openWin(n){ selected=n.id; winNode=n.id; winOpen=true; tab='Config'; renderCfg(); }

  const snap = () => { undo.push(JSON.stringify({n:wf.nodes,e:wf.edges})); redo.length=0; if(undo.length>50) undo.shift(); setDirty(); };
  const restore = s => { const o=JSON.parse(s); wf.nodes=o.n; wf.edges=o.e; ctl.redraw(); };
  function setDirty(){ const d=$('#saved'); if(d) d.textContent='Draft · autosaved just now'; }
  v.innerHTML = `<div class="ds" id="ds">
    <aside class="pal-side"><div class="sr"><button class="btn sm" id="pcb" aria-label="Collapse palette" title="Collapse / expand palette"></button><input class="t" id="pq2" placeholder="Search agent types…" aria-label="Search palette"></div><div id="pal"></div><div class="mute palhint" style="padding:10px 12px;font-size:11.5px">Drag onto the canvas or double-click to add. Drag from a right-hand dot to connect. Double-click a task on the canvas to configure it.</div></aside>
    <section class="cv-wrap"><div class="tb">
      <span class="name">${esc(wf.name)}</span><span class="chip mute plain" id="saved" style="white-space:nowrap">Draft · autosaved</span><span class="pill" style="white-space:nowrap">from v12</span>
      <span class="grow"></span>
      <button class="btn sm" id="un" title="Undo">${icon('undo')}</button><button class="btn sm" id="re" title="Redo">${icon('redo')}</button>
      <button class="btn sm" id="al">Auto-layout</button>
      <div class="seg"><button id="vd" class="on">Diagram</button><button id="vc">Code</button></div>
      <button class="btn" id="val">${icon('check')} Validate</button>
      <button class="btn" id="tr" title="Run with mock data on tasks that have it">${icon('play')} Test run</button>
      <button class="btn pri" id="pub">${icon('up')} Publish v13</button></div>
      <div id="main" style="display:flex;flex-direction:column;flex:1;min-height:0;position:relative"><div class="cv" id="cv"></div>
      <div class="valid" id="valid"><span class="w">▲ 2 warnings</span><span>Publish order: <span class="mono">prop.topic</span> is not defined in prod</span><span>Get customer: CRM API v4 available</span><span class="mute" style="margin-left:auto">Double-click a task to configure it</span></div></div>
    </section>
    <div class="grip gp" data-var="--pal-w" data-def="214" data-min="48" data-max="420" title="Drag to resize · double-click to reset"></div></div>`;
  const cv = $('#cv');
  const ctl = A.renderCanvas(cv, wf, {view, selected, snapshot:snap, onSelect:pick, onOpen:openWin, onChange:setDirty, onDrop:addNode});
  const fresh = () => ctl.redraw();

  /* palette */
  const groups = [...new Set(A.TYPES.map(t=>t.group))];
  const GIC = {Triggers:'bolt',Connectors:'plug','API calls':'book',Data:'code','Flow control':'branch','Split & Aggregate':'split','Async / Sync':'clock','AI & Agents':'brain','Mock & Test':'mock'};
  const ds = $('#ds'); const syncPal = () => { const c = A.getVar('--pal-w',214) < 100; ds.classList.toggle('pc',c); $('#pcb').innerHTML = icon('panel'); };
  const onVar = e => { if(e.detail.name==='--pal-w') syncPal(); }; document.addEventListener('varchange',onVar); A.cleanup.push(()=>document.removeEventListener('varchange',onVar));
  $('#pcb').onclick = () => { if(A.getVar('--pal-w',214)<100) A.setVar('--pal-w',A.palPrev||214); else { A.palPrev=A.getVar('--pal-w',214); A.setVar('--pal-w',48); } };
  function drawPal(q=''){
    $('#pal').innerHTML = groups.map(g=>{
      const items = A.TYPES.filter(t=>t.group===g && (t.label+t.sub+t.id).toLowerCase().includes(q.toLowerCase()));
      if(!items.length) return '';
      return `<div class="pg ${(!q && !['Triggers','Flow control','Data','API calls'].includes(g))?'closed':''}"><h4 title="${g}"><span class="gi">${icon(GIC[g]||'gear')}</span><span class="lb">${g}</span><span class="mute cnt">${items.length}</span></h4>${items.map(t=>`<div class="pit" draggable="true" data-t="${t.id}" title="${esc(t.sub)} · ${t.be==='cm'?'Camel runtime':'native Rust'}"><span class="ic" style="background:var(${A.CAT[t.cat]})">${icon(t.ic)}</span><span class="lb">${esc(t.label)}</span><small>${t.be==='cm'?'Camel':''}</small></div>`).join('')}</div>`;
    }).join('') || '<div class="empty" style="margin:12px">No agent type matches.</div>';
    $$('.pg>h4').forEach(h=>h.onclick=()=>{ if(ds.classList.contains('pc')){ A.setVar('--pal-w',A.palPrev||214); h.parentNode.classList.remove('closed'); } else h.parentNode.classList.toggle('closed'); });
    $$('.pit').forEach(p=>{ p.ondragstart=e=>e.dataTransfer.setData('text/plain',p.dataset.t); p.ondblclick=()=>addNode(p.dataset.t, (-view.x+300)/view.k, (-view.y+300)/view.k); });
  }
  syncPal(); drawPal(); $('#pq2').oninput = e => drawPal(e.target.value);

  function addNode(typeId,x,y){
    const t=typeOf(typeId); snap(); const id='n'+Math.random().toString(36).slice(2,6);
    const cont = ['flow.loop','flow.try','flow.parallel'].includes(typeId);
    const n = {id,type:typeId,label:t.label,sub:t.sub,x:Math.round(x),y:Math.round(y),cfg:{},badges:[]};
    if(cont){ Object.assign(n,{cont:1,w:typeId==='flow.try'?720:460,h:170,children:[]}); if(typeId==='flow.try') n.lanes=['try','catch','finally']; if(typeId==='flow.parallel') n.lanes=['branch A','branch B']; }
    else { const host=wf.nodes.find(c=>c.cont&&x>c.x&&x<c.x+c.w&&y>c.y&&y<c.y+c.h); if(host){host.children.push(id);} }
    wf.nodes.push(n); ctl.redraw(); selected=id; ctl.select(id); if(winOpen){ winNode=id; tab='Config'; renderCfg(); } toast(`Added “${t.label}”`);
  }

  /* toolbar */
  $('#un').onclick=()=>{ if(!undo.length) return toast('Nothing to undo'); redo.push(JSON.stringify({n:wf.nodes,e:wf.edges})); restore(undo.pop()); };
  $('#re').onclick=()=>{ if(!redo.length) return toast('Nothing to redo'); undo.push(JSON.stringify({n:wf.nodes,e:wf.edges})); restore(redo.pop()); };
  $('#al').onclick=()=>{ snap(); toast('Auto-layout applied (ELK)'); ctl.fit(); };
  $('#vd').onclick=()=>setMode('diagram'); $('#vc').onclick=()=>setMode('code');
  function setMode(m){ mode=m; $('#vd').classList.toggle('on',m==='diagram'); $('#vc').classList.toggle('on',m==='code');
    const main=$('#main'); if(m==='code'){ main.innerHTML=`<pre class="code" id="yaml">${esc(toYaml())}</pre>`; } else { main.innerHTML='<div class="cv" id="cv2"></div>'; Object.assign(view,{}); const c=A.renderCanvas($('#cv2'),wf,{view,snapshot:snap,onSelect:pick,onOpen:openWin,onChange:setDirty,onDrop:addNode}); ctl.redraw=c.redraw; ctl.select=c.select; ctl.fit=c.fit; } }
  function toYaml(){ return `apiVersion: aintegra/v1\nkind: Workflow\nmetadata: { id: ${wf.id}, name: ${wf.name} }\nspec:\n  mode: sync\n  properties: { topic: orders.created }\n  nodes:\n`+wf.nodes.map(n=>`    - id: ${n.id}\n      type: ${n.type}\n      label: "${n.label}"\n`+(Object.keys(n.cfg).length?'      config:\n'+Object.entries(n.cfg).map(([k,x])=>`        ${k}: ${JSON.stringify(x)}`).join('\n')+'\n':'')+(n.children?`      children: [${n.children.join(', ')}]\n`:'')).join('')+`  edges:\n`+wf.edges.map(e=>`    - [${e[0]}, ${e[1]}${e[2]?', "'+e[2]+'"':''}]`).join('\n')+'\n'; }
  $('#val').onclick=()=>A.modal('Validation',`<ul class="pf"><li>${icon('check')}<span>Graph is connected, one trigger, one terminal response on each path</span></li><li>${icon('check')}<span>All <span class="mono">\${}</span> references resolve in <b>dev</b></span></li><li><span class="warn-t">▲</span><span><b>Publish blocked for prod?</b> No — but <span class="mono">prop.topic</span> is not defined in <b>prod</b>. Define it before deploying.</span></li><li><span class="warn-t">▲</span><span>Get customer is pinned to CRM API v3; v4 is available with 1 breaking change.</span></li><li>${icon('check')}<span>Mock data is enabled on 1 task — it will be rejected on prod deployments.</span></li></ul>`);
  $('#pub').onclick=()=>A.openPublish&&A.openPublish();
  $('#tr').onclick=()=>{
    const order=['t1','f1','c1','m1','d1','k1','l1','r1']; toast('Test run started · 1 task uses mock data');
    const status={}; ctl.redraw(); let i=0;
    const step=()=>{ if(i>=order.length){ toast('Test run finished: succeeded in 412 ms (mocked: Get customer)'); return; }
      const id=order[i++]; status[id]='ok'; const n=wf.nodes.find(x=>x.id===id); const el=$(`.node[data-id="${id}"]`);
      if(el){ el.classList.add('st-ok','flash'); } if(id==='m1'){ const lp=$('.cont[data-id="loop1"]'); lp&&lp.classList.add('sel'); } setTimeout(step,380); };
    $$('.node').forEach(n=>n.classList.remove('st-ok')); setTimeout(step,200);
  };
  document.onkeydown = e => { if((e.key==='Delete'||e.key==='Backspace') && selected && !/INPUT|TEXTAREA|SELECT/.test(document.activeElement.tagName)){ snap(); wf.nodes=wf.nodes.filter(n=>n.id!==selected); wf.nodes.forEach(n=>{if(n.children)n.children=n.children.filter(c=>c!==selected)}); wf.edges=wf.edges.filter(x=>x[0]!==selected&&x[1]!==selected); if(winNode===selected){ winOpen=false; } selected=null; ctl.redraw(); renderCfg(); } };
  A.cleanup.push(()=>{document.onkeydown=null;});
  let drawN = 0;

  /* ---------- config panel ---------- */
  const TABS = ['Config','Request','Response','Mapping','Script','Mock','Errors','Last run'];
  function renderCfg(){
    const n=wf.nodes.find(x=>x.id===winNode);
    if(!n || !winOpen){ win.classList.add('hide'); return; }
    const el=win; win.classList.remove('hide');
    const t=typeOf(n.type);
    el.innerHTML = `<div class="hd wh" title="Drag to move · double-click to maximize"><span class="ic" style="background:var(${A.CAT[t.cat]})">${icon(t.ic)}</span><div style="flex:1;min-width:0"><b>${esc(n.label)}</b><span class="mute mono">${n.id} · ${t.id} · ${t.be==='cm'?'Camel runtime':'native Rust agent'}</span></div><button class="btn sm" data-wmax title="Maximize / restore" aria-label="Maximize">⤢</button><button class="btn sm" data-wx title="Close" aria-label="Close">✕</button></div>
      <div class="tabs">${TABS.map(x=>`<button class="${x===tab?'on':''}" data-t="${x}">${x}</button>`).join('')}</div><div class="body" id="cb"></div>`;
    $$('.tabs button',el).forEach(b=>b.onclick=()=>{tab=b.dataset.t;renderCfg();});
    $('[data-wx]',el).onclick=()=>{ winOpen=false; renderCfg(); }; $('[data-wmax]',el).onclick=()=>el.classList.toggle('max');
    const body=$('#cb'); ({Config:cfgTab,Request:reqTab,Response:resTab,Mapping:mapTab,Script:scriptTab,Mock:mockTab,Errors:errTab,'Last run':runTab})[tab](body,n,t);
    A.wireFields(body,(k,val)=>{ if(k==='_label'){ n.label=val; } else if(k.startsWith('cfg.')) n.cfg[k.slice(4)]=val; setDirty(); });
  }
  const F = (n,k,l,o) => A.efield('cfg.'+k,l,n.cfg[k],o);
  function cfgTab(b,n,t){
    let h = A.efield('_label','Task name',n.label);
    switch(n.type){
      case 'trigger.webhook': h+=F(n,'path','Path',{hint:'served at /hooks/erp/…'})+F(n,'method','Method',{type:'select',options:['POST','PUT','GET']})+F(n,'auth','Authentication',{type:'select',options:['None','API key','HMAC signature','JWT / OIDC (Keycloak)','mTLS']})+F(n,'secret','Signing secret')+F(n,'mode','Flow mode',{type:'select',options:['Sync — respond at end','Async — acknowledge now']}); break;
      case 'data.format': h+=`<div class="chip mute plain" style="margin-bottom:10px">Adapter inserted automatically — payload is XML, internals are JSON</div>`+F(n,'direction','Direction',{type:'select',options:['to_json','from_json']})+F(n,'format','Format',{type:'select',options:['XML','CSV','YAML','SOAP envelope','Form URL-encoded','Protobuf','Avro','Fixed width','Text']})+F(n,'hints','Array hints',{hint:'which XML elements are lists'}); break;
      case 'api.catalog': h+=`<div class="card" style="margin-bottom:12px"><div class="bd" style="padding:8px 10px">${A.chip('warn','v4 available')} CRM API <b>v4</b> changes <span class="mono">getCustomer</span> response (1 breaking). <a href="#/catalog/crm" >View diff</a> · <a href="#" id="upg">Upgrade assistant</a></div></div>`+F(n,'api','API',{type:'select',options:['CRM API','Orders API','Payments API']})+F(n,'version','Version',{type:'select',options:['v3 (pinned)','v4']})+F(n,'operation','Operation',{type:'select',options:['getCustomer','listCustomers','createCustomer','updateCustomer']})+F(n,'connection','Connection',{type:'select',options:['crm_prod','crm_test']})+F(n,'exec','Execution',{type:'select',options:['Wait for result','Fire and continue (async)']}); break;
      case 'kafka.produce': h+=F(n,'connection','Connection',{type:'select',options:['kafka_main','kafka_audit']})+F(n,'topic','Topic',{hint:'property, variable or literal'})+F(n,'key','Message key')+F(n,'payload','Payload')+F(n,'headers','Headers',{type:'area'})+F(n,'acks','Acks',{type:'select',options:['all','1','0']}); break;
      case 'flow.loop': h+=F(n,'collection','Collection')+F(n,'item','Item variable name')+F(n,'mode','Mode',{type:'select',options:['For each','While','Until']})+F(n,'max','Max iterations (guard)')+F(n,'conc','Concurrency'); break;
      case 'flow.decision': h+=F(n,'cond','Condition',{hint:'inline script returns true/false'})+F(n,'lang','Language',{type:'select',options:['JavaScript','JSONata']}); break;
      case 'api.http': h+=F(n,'method','Method',{type:'select',options:['GET','POST','PUT','PATCH','DELETE']})+F(n,'url','URL')+F(n,'headers','Headers',{type:'area'})+F(n,'body','Body')+F(n,'timeout','Timeout (ms)'); break;
      case 'flow.respond': h+=F(n,'status','Status code')+F(n,'body','Body',{type:'area'}); break;
      case 'data.setprop': h+=F(n,'name','Property name')+F(n,'value','Value'); break;
      case 'data.map': h+=`<p class="mute">Use the <b>Mapping</b> tab to link request fields → properties → response.</p>`; break;
      case 'flow.try': h+=`<p class="mute">Children in the <b>try</b> lane run first. If one fails, the <b>catch</b> lane runs; <b>finally</b> always runs.</p>`; break;
      default: h+=A.efield('cfg.note','Description',n.cfg.note||'',{type:'area'});
    }
    h += `<div class="fld"><label>Execution flow</label><div class="seg" id="fl"><button data-f="sync" class="${(n.badges||[]).includes('async')?'':'on'}">Sync</button><button data-f="async" class="${(n.badges||[]).includes('async')?'on':''}">Async</button></div></div>`;
    b.innerHTML = h;
    const upg=$('#upg',b); if(upg) upg.onclick=e=>{e.preventDefault();A.modal('Upgrade CRM API v3 → v4',`<p>Impact on <b>Order Sync</b>:</p><div class="diffl del">− response.customer.fullName (removed, required) — used by <span class="mono">Get customer</span> mapping</div><div class="diffl add">+ response.customer.name</div><div class="diffl add">+ response.customer.tier (optional)</div><p class="mute">Mapping rows that need attention are marked after upgrade.</p>`,[{t:'Cancel'},{t:'Upgrade and review mapping',pri:1,fn:()=>toast('Pinned to v4 — 1 mapping to fix')}]);};
    $$('#fl button',b).forEach(x=>x.onclick=()=>{ n.badges=(n.badges||[]).filter(z=>z!=='async'&&z!=='sync'); n.badges.push(x.dataset.f); ctl.redraw(); renderCfg(); });
  }
  const sch = {};
  const schState = (n,which) => sch[n.id+which] = sch[n.id+which] || {mode: n.type==='api.catalog'?'Catalog':'Manual', rows:[['customerId','string','✓'],['total','number',''],['items','array','✓'],['currency','string','']]};
  const SAMPLE = {string:'sample',number:12.5,boolean:true,object:{},array:[]};
  function schemaSummary(n,which){
    const s = schState(n,which);
    return `<div class="card" style="margin-bottom:6px"><div class="hd">${A.chip('mute','source: '+s.mode)}<span class="mute">${s.rows.length} fields</span><span style="margin-left:auto"><button class="btn sm pri" data-sw="${which}">${icon('code')} Open schema editor</button></span></div><div class="bd" style="padding:6px 10px"><div class="mono" style="line-height:1.7">${s.rows.map(r=>`${esc(r[0])}${r[2]?'<span class="bad-t">*</span>':''} <span class="mute">${r[1]}</span>`).join(' · ')}</div></div></div>`;
  }
  function wireSummary(b,n,which){ const x=$('[data-sw]',b); if(x) x.onclick=()=>openSchemaWin(n,which); }
  function openSchemaWin(n,which){
    const w = A.openWin('schema-'+n.id+which,{key:'schema',title:'Schema · '+n.label+' · '+(which==='req'?'request':'response'),sub:'used only by this task — not added to the catalog',icon:'code',color:'--c-data',w:820,h:540,x:200,y:110});
    const fill = () => {
      const s = schState(n,which); const obj = {}; s.rows.forEach(r=>obj[r[0]]=SAMPLE[r[1]]);
      const js = {type:'object',required:s.rows.filter(r=>r[2]).map(r=>r[0]),properties:Object.fromEntries(s.rows.map(r=>[r[0],{type:r[1]}]))};
      w.body.innerHTML = `<div class="two"><div>${schemaEditor(n,which)}</div><div><h4 style="margin:0 0 6px">Sample payload</h4><div class="out json">${A.hl(obj)}</div><h4 style="margin:12px 0 6px">JSON Schema</h4><div class="out json">${A.hl(js)}</div><p class="mute">Changes apply to the task immediately.</p></div></div>`;
      wireSchema(w.body,n,which,()=>{ fill(); renderCfg(); });
    };
    fill();
  }
  function schemaEditor(n,which){
    const s = schState(n,which);
    const rows = s.rows.map((r,i)=>`<div class="r"><input class="t" value="${esc(r[0])}"><select class="t">${['string','number','boolean','object','array'].map(x=>`<option ${x===r[1]?'selected':''}>${x}</option>`).join('')}</select><button class="btn sm" title="Required" data-req="${i}">${r[2]||'·'}</button><button class="btn sm" data-del="${i}" aria-label="Remove field">×</button></div>`).join('');
    const body = {
      Manual:`<div class="sch">${rows}</div><div style="margin-top:6px;display:flex;gap:6px"><button class="btn sm" data-add>+ Add field</button><button class="btn sm" data-infer>Infer from sample JSON</button></div>`,
      'JSON Schema':`<textarea class="t" rows="9" spellcheck="false">{\n  "type": "object",\n  "required": ["customerId","items"],\n  "properties": {\n    "customerId": {"type":"string"},\n    "total": {"type":"number"},\n    "items": {"type":"array","items":{"type":"object"}}\n  }\n}</textarea>`,
      Upload:`<div class="drop" data-drop>Drop a JSON Schema, OpenAPI fragment, XSD or WSDL here, or click to browse<br><small>Used only by this task — not added to the API catalog.</small></div>`,
      Catalog:`<div class="fld"><label>From catalog</label><select class="t"><option>CRM API v3 · getCustomer · ${which==='req'?'request':'200 response'}</option><option>Orders API v2 · createOrder</option></select></div><div class="sch">${rows}</div><p class="mute" style="margin:6px 0 0">Read-only — comes from the pinned catalog version.</p>`
    }[s.mode];
    return `<div class="fld"><label>Schema source <span class="mute">· define here, upload, or pick from catalog</span></label><div class="seg" id="sm">${['Manual','JSON Schema','Upload','Catalog'].map(m=>`<button class="${m===s.mode?'on':''}" data-m="${m}">${m}</button>`).join('')}</div></div>${body}`;
  }
  function wireSchema(b,n,which,re){
    const s=sch[n.id+which]; re = re || (()=>renderCfg());
    $$('#sm button',b).forEach(x=>x.onclick=()=>{s.mode=x.dataset.m;re();});
    const add=$('[data-add]',b); if(add) add.onclick=()=>{s.rows.push(['newField','string','']);re();};
    $$('[data-del]',b).forEach(x=>x.onclick=()=>{s.rows.splice(+x.dataset.del,1);re();});
    $$('[data-req]',b).forEach(x=>x.onclick=()=>{const r=s.rows[+x.dataset.req];r[2]=r[2]?'':'✓';re();});
    const inf=$('[data-infer]',b); if(inf) inf.onclick=()=>A.modal('Infer schema',`<textarea class="t" rows="8">{"orderId":"SO-1","total":12.5,"paid":true,"lines":[{"sku":"A-1","qty":2}]}</textarea>`,[{t:'Cancel'},{t:'Infer fields',pri:1,fn:()=>{s.rows=[['orderId','string','✓'],['total','number',''],['paid','boolean',''],['lines','array','']];re();}}]);
    const dr=$('[data-drop]',b); if(dr){ dr.onclick=()=>toast('File browser (mock)'); dr.ondragover=e=>{e.preventDefault();dr.classList.add('over')}; dr.ondrop=e=>{e.preventDefault();s.mode='Manual';toast('Schema parsed: 4 fields');re();}; }
  }
  function reqTab(b,n){
    b.innerHTML = `<h4 style="margin:0 0 8px">Request schema</h4>${schemaSummary(n,'req')}<h4 style="margin:16px 0 8px">Request parameters</h4>`+
      A.efield('cfg.p_id','id',n.cfg.p_id||'${item.customerId}',{hint:'path parameter'})+A.efield('cfg.p_fields','fields',n.cfg.p_fields||'name,tier,email',{hint:'query'})+A.efield('cfg.p_auth','Authorization',n.cfg.p_auth||'Bearer ${secret.crm.key}',{hint:'header'}); wireSummary(b,n,'req');
  }
  function resTab(b,n){
    b.innerHTML = `<h4 style="margin:0 0 8px">Response schema</h4>${schemaSummary(n,'res')}<h4 style="margin:16px 0 8px">Store response in properties</h4>`+
      A.efield('cfg.r1','prop.customer',n.cfg.r1||'$.body.customer',{hint:'JSONPath or JSONata'})+A.efield('cfg.r2','prop.customerTier',n.cfg.r2||"{{ body.customer.tier || 'standard' }}"); wireSummary(b,n,'res');
  }
  const links = [[0,0],[1,1],[2,2],[0,3],['m0','r0'],['m1','r1'],['m2','r2']];
  function mapTab(b,n){
    const L=['body.customerId','body.total','body.items[].sku','body.currency'], M=['prop.customer.id','prop.orderTotal','prop.skus','prop.currency'], R=['response.orderId','response.total','response.lines[]'];
    const lk = n._links = n._links || [['L0','M0'],['L1','M1'],['L2','M2'],['L3','M3'],['M0','R0'],['M1','R1'],['M2','R2']];
    b.innerHTML = `<p class="mute" style="margin-top:0">Upstream request → <b>properties</b> → task response. Click a field, then another, to link or unlink.</p><div class="mapgrid" id="mg"><svg id="msv"></svg>
      <div class="col"><h5>Request (from upstream)</h5>${L.map((x,i)=>`<div class="f" data-id="L${i}">${x}<small>${['str','num','arr','str'][i]}</small></div>`).join('')}</div>
      <div class="col"><h5>Properties</h5>${M.map((x,i)=>`<div class="f" data-id="M${i}">${x}</div>`).join('')}<div class="f" style="border-style:dashed;color:var(--mute)" data-add>+ property</div></div>
      <div class="col"><h5>Response (to downstream)</h5>${R.map((x,i)=>`<div class="f" data-id="R${i}">${x}</div>`).join('')}</div></div>
      <div class="ef"><label>Link expression <span class="mute">· prop.orderTotal</span></label><input class="t" data-k="cfg.expr" value="\${body.total} * 1.2" ><div class="prev"></div></div>
      <div class="mute">Type coercion: number → number · default if missing: <span class="pill">0</span></div>`;
    const mg=$('#mg',b); let pick=null;
    const draw=()=>{ const r=mg.getBoundingClientRect(); const p=id=>$(`[data-id="${id}"]`,mg); $('#msv',b).innerHTML = lk.map(([a,c])=>{ const A_=p(a).getBoundingClientRect(), B_=p(c).getBoundingClientRect(); const x1=A_.right-r.left,y1=A_.top+A_.height/2-r.top,x2=B_.left-r.left,y2=B_.top+B_.height/2-r.top,dx=(x2-x1)/2; return `<path d="M${x1} ${y1}C${x1+dx} ${y1} ${x2-dx} ${y2} ${x2} ${y2}"/>`; }).join(''); };
    $$('.f[data-id]',mg).forEach(f=>f.onclick=()=>{ if(!pick){pick=f.dataset.id;f.classList.add('pick');return;} const a=pick,c=f.dataset.id; $$('.pick',mg).forEach(x=>x.classList.remove('pick')); pick=null; if(a[0]===c[0]||(a[0]==='R')||(a[0]==='M'&&c[0]==='L')) return toast('Link left → right only',1); const i=lk.findIndex(l=>l[0]===a&&l[1]===c); if(i>=0) lk.splice(i,1); else lk.push([a,c]); draw(); });
    $('[data-add]',mg).onclick=()=>toast('Property added (mock)'); requestAnimationFrame(draw);
  }
  let lang = 'JavaScript';
  const DEF_JS = `// body, headers, props, vars, secrets, task('id').output, log\nconst total = body.items.reduce((s,i)=>s + i.qty * i.price, 0);\nlog.info('computed total', total);\nprops.orderTotal = total;\nreturn { ...body, total };`;
  const DEF_JN = `$sum(items.(qty * price))`;
  function scriptTab(b,n){
    const code = n.cfg.script || DEF_JS;
    b.innerHTML = `<div class="card"><div class="hd">${A.chip('mute',lang)}<span class="mute">sandboxed · CPU 50 ms · 16 MB</span><span style="margin-left:auto"><button class="btn sm pri" id="osw">${icon('code')} Open script editor</button></span></div><pre class="code" style="max-height:230px;border-radius:0 0 6px 6px">${esc(code)}</pre></div>
      <p class="mute">Use the editor window to write, format and test the script against sample input, mock data or a past execution. Short expressions can also be typed inline in any field with the <span class="mono">ƒ</span> toggle.</p>`;
    $('#osw',b).onclick = () => openScriptWin(n);
  }
  function openScriptWin(n){
    const w = A.openWin('script-'+n.id,{key:'script',title:'Script · '+n.label,sub:n.id+' · sandbox: CPU 50 ms · 16 MB · no network',icon:'code',color:'--c-data',w:940,h:600,x:150,y:90,flush:1});
    const sample = JSON.stringify({customerId:'C-1042',total:1280.5,currency:'EUR',items:[{sku:'A-1',qty:2,price:100},{sku:'B-7',qty:1,price:1080.5}]},null,2);
    const draw = () => {
      w.body.innerHTML = `<div class="stb"><select class="t" id="lg"><option ${lang==='JavaScript'?'selected':''}>JavaScript</option><option ${lang==='JSONata'?'selected':''}>JSONata</option></select><select class="t"><option>Used for: Mapping</option><option>Transformation</option><option>Decision</option><option>Loop control</option><option>Aggregation</option><option>Error classification</option></select><button class="btn sm" id="fmt">Format</button><span style="flex:1"></span><select class="t"><option>Input: sample</option><option>Input: mock data</option><option>Input: last execution (exe_01HZ4F…)</option></select><button class="btn pri sm" id="run">${icon('play')} Run</button></div>
        <div class="two2"><div class="edcol"><div class="ed big"><div class="ln" id="ln"></div><textarea id="src" spellcheck="false" aria-label="Script source">${esc(lang==='JavaScript'?(n.cfg.script||DEF_JS):DEF_JN)}</textarea></div></div>
        <div class="iocol"><h5>Input</h5><textarea class="t" id="inp" style="min-height:150px;flex:1">${esc(sample)}</textarea><h5>Output</h5><div class="out" id="so" style="flex:1;max-height:none">Press Run to execute in the sandbox.</div></div></div>`;
      const src=$('#src',w.body), ln=$('#ln',w.body);
      const upd=()=>{ ln.textContent=src.value.split('\n').map((_,i)=>i+1).join('\n'); }; upd();
      src.oninput=()=>{ upd(); if(lang==='JavaScript') n.cfg.script=src.value; setDirty(); if(winOpen&&tab==='Script') renderCfg(); };
      src.onscroll=()=>{ ln.scrollTop=src.scrollTop; };
      $('#lg',w.body).onchange=e=>{ lang=e.target.value; draw(); if(winOpen&&tab==='Script') renderCfg(); };
      $('#fmt',w.body).onclick=()=>toast('Formatted');
      $('#run',w.body).onclick=()=>{ const so=$('#so',w.body); so.textContent='▶ running…'; setTimeout(()=>{ so.innerHTML = `<span style="color:#7F90A8">console</span>\nINFO computed total 1280.5\n\n<span style="color:#7F90A8">result · 3 ms · 0.4 MB</span>\n${A.hl({customerId:'C-1042',total:1280.5,currency:'EUR',items:[{sku:'A-1',qty:2},{sku:'B-7',qty:1}]})}\n\n<span style="color:#7F90A8">properties changed</span>\nprops.orderTotal = 1280.5`; },350); };
    };
    draw();
  }
  const mock = {mode:'Generated'};
  function mockTab(b,n){
    b.innerHTML = `<div class="fld"><label>Mock mode <span class="mute">· this task only</span></label><div class="seg" id="mm2">${['Off','Static','Generated','Scenarios'].map(m=>`<button class="${m===mock.mode?'on':''}">${m}</button>`).join('')}</div></div>
      ${mock.mode==='Off'?'<div class="empty">Mock is off. This task calls the real CRM API when the workflow runs.</div>':`
      <div class="fld"><label>Source</label><div>Generated from <b>CRM API v3 · getCustomer · 200</b> — examples first, then schema rules. Seed <span class="pill">1042</span> <button class="btn sm" id="rg">Regenerate</button></div></div>
      <div class="fld"><label>Scenarios</label><table class="g"><tbody>
        <tr><td><input type="radio" name="sc" checked aria-label="Use success"></td><td>Success (200)</td><td>${A.chip('ok','default')}</td></tr>
        <tr><td><input type="radio" name="sc" aria-label="Use not found"></td><td>Not found (404)</td><td>${A.chip('warn','error path')}</td></tr>
        <tr><td><input type="radio" name="sc" aria-label="Use server error"></td><td>Server error (503)</td><td>${A.chip('bad','triggers retry')}</td></tr>
        <tr><td><input type="radio" name="sc" aria-label="Use empty"></td><td>Empty customer</td><td>${A.chip('mute','edge case')}</td></tr></tbody></table></div>
      <div class="fld"><label>Preview</label><div class="out json" id="mp">${A.hl({id:'C-1042',name:'Acme Ltd',tier:'gold',email:'ops@acme.example',addresses:[{city:'Lisbon',country:'PT'}]})}</div></div>
      <div class="chip warn plain">Mocked tasks are tagged in test runs and blocked from prod deployments</div>`}`;
    $$('#mm2 button',b).forEach(x=>x.onclick=()=>{mock.mode=x.textContent;if(mock.mode!=='Off'){n.badges=[...new Set([...(n.badges||[]),'mock'])]}else{n.badges=(n.badges||[]).filter(z=>z!=='mock')} ctl.redraw();renderCfg();});
    const rg=$('#rg',b); if(rg) rg.onclick=()=>{ $('#mp',b).innerHTML=A.hl({id:'C-'+Math.floor(Math.random()*9000+1000),name:['Globex SA','Initech','Umbrella Co'][Math.floor(Math.random()*3)],tier:['gold','silver'][Math.floor(Math.random()*2)],email:'billing@example.test',addresses:[{city:'Porto',country:'PT'}]}); };
  }
  function errTab(b,n){
    b.innerHTML = A.efield('cfg.retry','Max attempts','3')+`<div class="fld"><label>Backoff</label><select class="t"><option>Exponential with jitter</option><option>Fixed</option><option>None</option></select></div>`+A.efield('cfg.delay','Initial delay (ms)','500')+A.efield('cfg.tmo','Timeout (ms)','15000')+
      `<div class="fld"><label>When it still fails</label><select class="t"><option>Go to catch lane</option><option>Fail the workflow</option><option>Continue with default output</option></select></div>`+A.efield('cfg.idem','Idempotency key',"${var.orderId}-${item.sku}",{hint:'prevents duplicates after a restart'})+`<div class="fld"><label>Circuit breaker</label><label style="color:var(--text)"><input type="checkbox" checked> Open after 5 failures in 30 s</label></div>`;
  }
  function runTab(b,n){
    b.innerHTML = `<p style="margin-top:0">Last run: <a href="#/executions/exe_01HZ4F8K2">exe_01HZ4F8K2</a> ${A.chip('bad','failed')} · v12 · 12:00:58</p><div class="logs">${[
      ['12:00:58.211','INFO','task.started  attempt 1'],['12:00:58.214','DEBUG','input  {"id":"C-1042","fields":"name,tier,email"}'],['12:00:58.902','WARN','HTTP 502 from crm.internal — retrying in 500 ms'],
      ['12:00:59.470','WARN','attempt 2 failed: connect timeout'],['12:01:01.050','ERROR','attempt 3 failed: UPSTREAM_ERROR 502']].map(l=>`<div><span class="L-DEBUG">${l[0]}</span> <span class="L-${l[1]}">${l[1].padEnd(5)}</span> ${esc(l[2])}</div>`).join('')}</div>`;
  }
  renderCfg();
});
})();
