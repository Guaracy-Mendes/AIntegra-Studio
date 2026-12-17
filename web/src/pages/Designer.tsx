import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { ReactFlow, ReactFlowProvider, Background, Controls, MiniMap, Handle, Position, addEdge, useNodesState, useEdgesState, useReactFlow,
  type Connection, type Edge, type Node, type NodeProps } from '@xyflow/react'
import { api, type AgentDesc, type Json } from '../api'
import { go } from '../App'

const CodeEditor = lazy(() => import('../editor/CodeEditor'))
const CODE_FIELDS: Record<string, string> = { script: 'javascript', condition: 'javascript', query: 'sql', expression: 'plaintext', goal: 'plaintext', system: 'plaintext' }
/** Infer a JSON Schema (draft 2020-12 subset) from a sample value; objects list every key as required. */
export function inferSchema(v: Json): Json {
  if (v === null) return { type: 'null' }
  if (Array.isArray(v)) return { type: 'array', items: v.length ? inferSchema(v[0]) : {} }
  switch (typeof v) {
    case 'string': return { type: 'string' }
    case 'boolean': return { type: 'boolean' }
    case 'number': return { type: Number.isInteger(v) ? 'integer' : 'number' }
    default: return { type: 'object', required: Object.keys(v), properties: Object.fromEntries(Object.entries(v).map(([k, x]) => [k, inferSchema(x)])) }
  }
}
const CONTAINERS = ['flow.loop', 'flow.try', 'flow.parallel']
const catColor: Record<string, string> = { Triggers: '#2f9e44', 'Flow control': '#7048e8', Data: '#1971c2', 'API calls': '#e8590c', 'AI & Agents': '#c2255c', Connectors: '#0c8599', 'Mock & Test': '#868e96' }

type Doc = Json
interface NData extends Record<string, unknown> { doc: Doc; cat: string }

function AgentNode({ data, selected }: NodeProps<Node<NData>>) {
  const d = data.doc
  return (
    <div className={'fnode' + (selected ? ' sel' : '') + (d._parent ? ' child' : '') + (d.mock?.enabled ? ' mocked' : '')} style={{ borderLeftColor: catColor[data.cat] ?? '#868e96' }}>
      {!d.type.startsWith('trigger.') && <Handle type="target" position={Position.Left} />}
      <div className="t">{d.label || d.id}</div>
      <div className="s">{d.type}{CONTAINERS.includes(d.type) ? ` · ${(d.children ?? []).length} inside` : ''}{d.mock?.enabled ? ' · mock' : ''}</div>
      <Handle type="source" position={Position.Right} />
    </div>
  )
}
const nodeTypes = { agent: AgentNode }

function toFlow(doc: Doc, cats: Record<string, string>): { nodes: Node<NData>[]; edges: Edge[] } {
  const parent: Record<string, string> = {}
  for (const n of doc.nodes) for (const c of n.children ?? []) parent[c] = n.id
  const nodes = doc.nodes.map((n: Doc, i: number) => ({
    id: n.id, type: 'agent', position: { x: n.x ?? 80 + i * 200, y: n.y ?? 120 },
    data: { doc: { ...n, _parent: parent[n.id] }, cat: cats[n.type] ?? 'Flow control' },
  }))
  const edges = (doc.edges ?? []).map((e: Doc, i: number) => {
    const [from, to, label, kind] = Array.isArray(e) ? e : [e.from, e.to, e.label, e.kind]
    return { id: `e${i}-${from}-${to}`, source: from, target: to, label: label || undefined, data: { kind }, markerEnd: { type: 'arrowclosed' as const } }
  })
  return { nodes, edges }
}

function toDoc(base: Doc, nodes: Node<NData>[], edges: Edge[]): Doc {
  return {
    ...base,
    nodes: nodes.map(n => {
      const { _parent, ...d } = n.data.doc
      return { ...d, x: Math.round(n.position.x), y: Math.round(n.position.y) }
    }),
    edges: edges.map(e => [e.source, e.target, (e.label as string) ?? '', (e.data as Json)?.kind ?? ''].slice(0, (e.data as Json)?.kind ? 4 : e.label ? 3 : 2)),
  }
}

export function Designer({ id }: { id: string }) {
  return <ReactFlowProvider><DesignerInner id={id} /></ReactFlowProvider>
}

function DesignerInner({ id }: { id: string }) {
  const [agents, setAgents] = useState<AgentDesc[]>([])
  const [base, setBase] = useState<Doc>({})
  const [nodes, setNodes, onNodesChange] = useNodesState<Node<NData>>([])
  const [edges, setEdges, onEdgesChange] = useEdgesState<Edge>([])
  const [selected, setSelected] = useState<string | null>(null)
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null)
  const [dirty, setDirty] = useState(false)
  const [runOpen, setRunOpen] = useState(false)
  const [issues, setIssues] = useState<Json[]>([])
  const rf = useReactFlow()
  const cats = useMemo(() => Object.fromEntries(agents.map(a => [a.type_id, a.category])), [agents])
  const counter = useRef(1)

  useEffect(() => {
    Promise.all([api.get('/v1/agents'), api.get('/v1/workflows/' + id)]).then(([a, w]) => {
      setAgents(a.items)
      const c = Object.fromEntries(a.items.map((x: AgentDesc) => [x.type_id, x.category]))
      const f = toFlow(w.draft, c)
      setBase(w.draft); setNodes(f.nodes); setEdges(f.edges)
      counter.current = w.draft.nodes.length + 1
    }).catch(e => setMsg({ ok: false, text: e.message }))
  }, [id])

  const mark = () => setDirty(true)
  const onConnect = useCallback((c: Connection) => {
    setEdges(es => {
      const src = nodes.find(n => n.id === c.source)
      let label: string | undefined
      if (src?.data.doc.type === 'flow.decision') label = es.some(e => e.source === c.source && e.label === 'true') ? 'false' : 'true'
      return addEdge({ ...c, label, markerEnd: { type: 'arrowclosed' } }, es)
    }); mark()
  }, [nodes])

  const addNode = (a: AgentDesc, pos?: { x: number; y: number }) => {
    const nid = `${a.type_id.split('.').pop()}_${counter.current++}`
    const p = pos ?? { x: 120 + (nodes.length % 5) * 40, y: 80 + (nodes.length % 6) * 70 }
    setNodes(ns => [...ns, { id: nid, type: 'agent', position: p, data: { cat: a.category, doc: { id: nid, type: a.type_id, label: a.label, config: {}, children: CONTAINERS.includes(a.type_id) ? [] : undefined } } }])
    setSelected(nid); mark()
  }
  const onDrop = (ev: React.DragEvent) => {
    ev.preventDefault()
    const t = ev.dataTransfer.getData('application/aintegra-agent'); const a = agents.find(x => x.type_id === t)
    if (a) addNode(a, rf.screenToFlowPosition({ x: ev.clientX, y: ev.clientY }))
  }
  const updateNode = (nid: string, fn: (d: Doc) => Doc) => { setNodes(ns => ns.map(n => n.id === nid ? { ...n, data: { ...n.data, doc: fn(n.data.doc) } } : n)); mark() }
  // Moving a node into/out of a container keeps container.children, child.lane and _parent consistent.
  const setParent = (nid: string, parent: string, lane?: string) => {
    setNodes(ns => ns.map(n => {
      const d = { ...n.data.doc }
      if (d.children) d.children = d.children.filter((c: string) => c !== nid)
      if (n.id === parent) d.children = [...(d.children ?? []), nid]
      if (n.id === nid) { d._parent = parent || undefined; d.lane = parent && lane ? lane : undefined }
      return { ...n, data: { ...n.data, doc: d } }
    })); mark()
  }
  const del = () => {
    if (!selected) return
    setNodes(ns => ns.filter(n => n.id !== selected).map(n => n.data.doc.children?.includes(selected) ? { ...n, data: { ...n.data, doc: { ...n.data.doc, children: n.data.doc.children.filter((c: string) => c !== selected) } } } : n))
    setEdges(es => es.filter(e => e.source !== selected && e.target !== selected)); setSelected(null); mark()
  }
  const doc = () => toDoc(base, nodes, edges)
  const save = async () => { try { await api.put('/v1/workflows/' + id, doc()); setDirty(false); setMsg({ ok: true, text: 'Saved' }); return true } catch (e: any) { setMsg({ ok: false, text: e.message }); return false } }
  const validate = async () => { if (!(await save())) return; const r = await api.post(`/v1/workflows/${id}/validate`); setIssues(r.issues); setMsg({ ok: r.valid, text: r.valid ? 'Valid' : `${r.issues.filter((i: Json) => i.level === 'error').length} error(s)` }) }
  const publish = async () => { if (!(await save())) return; try { const r = await api.post(`/v1/workflows/${id}/publish`, {}); setMsg({ ok: true, text: r.unchanged ? `No changes since v${r.version}` : `Published v${r.version}` }) } catch (e: any) { setMsg({ ok: false, text: e.message }) } }

  const sel = nodes.find(n => n.id === selected)
  const containers = nodes.filter(n => CONTAINERS.includes(n.data.doc.type) && n.id !== selected)
  const groups = useMemo(() => { const g: Record<string, AgentDesc[]> = {}; for (const a of agents) (g[a.category] ??= []).push(a); return g }, [agents])

  return (
    <div className="designer">
      <aside className="palette">
        <h3>Agents</h3>
        {Object.entries(groups).map(([cat, list]) => (
          <details key={cat} open={['Triggers', 'Flow control', 'Data', 'API calls'].includes(cat)}>
            <summary><i style={{ background: catColor[cat] ?? '#868e96' }} />{cat}</summary>
            {list.map(a => (
              <div key={a.type_id} className={'pal' + (a.implemented ? '' : ' off')} draggable={a.implemented} title={a.implemented ? a.description : 'Not implemented yet'}
                onDragStart={e => e.dataTransfer.setData('application/aintegra-agent', a.type_id)} onClick={() => a.implemented && addNode(a)}>{a.label}</div>))}
          </details>))}
      </aside>
      <div className="canvas">
        <div className="toolbar">
          <input className="wfname" value={base.name ?? ''} onChange={e => { setBase({ ...base, name: e.target.value }); mark() }} />
          <select value={base.mode ?? 'sync'} onChange={e => { setBase({ ...base, mode: e.target.value }); mark() }}><option value="sync">sync</option><option value="async">async</option></select>
          <span className="grow" />
          {msg && <span className={msg.ok ? 'ok' : 'error'}>{msg.text}</span>}
          {dirty && <span className="muted">unsaved</span>}
          <button onClick={save}>Save</button><button onClick={validate}>Validate</button><button onClick={publish}>Publish</button>
          <button className="primary" onClick={() => setRunOpen(true)}>Run</button>
          <button onClick={() => go('workflows')}>Close</button>
        </div>
        <div className="flow" onDragOver={e => e.preventDefault()} onDrop={onDrop}>
          <ReactFlow nodes={nodes} edges={edges} nodeTypes={nodeTypes} fitView
            onNodesChange={c => { onNodesChange(c); if ((Array.isArray(c) ? (c as unknown as any[]) : []).some(x => x.type === "position" && x.dragging === false)) mark() }}
            onEdgesChange={c => { onEdgesChange(c); if ((Array.isArray(c) ? (c as unknown as any[]) : []).some(x => x.type === "remove")) mark() }}
            onConnect={onConnect} onNodeClick={(_, n) => setSelected(n.id)} onPaneClick={() => setSelected(null)}
            onEdgeDoubleClick={(_, e) => { const l = prompt('Edge label (e.g. true / false)', (e.label as string) ?? ''); if (l !== null) { setEdges(es => es.map(x => x.id === e.id ? { ...x, label: l || undefined } : x)); mark() } }}
            deleteKeyCode={null}>
            <Background /><Controls /><MiniMap pannable zoomable />
          </ReactFlow>
          {issues.length > 0 && <div className="issues"><b>Validation</b><button className="x" onClick={() => setIssues([])}>×</button>
            {issues.map((i, k) => <div key={k} className={i.level}>{i.node ? <a onClick={() => setSelected(i.node)}>{i.node}</a> : null} {i.message}</div>)}</div>}
        </div>
      </div>
      {sel && <ConfigWindow key={sel.id} node={sel} agent={agents.find(a => a.type_id === sel.data.doc.type)} containers={containers}
        onChange={fn => updateNode(sel.id, fn)} onParent={(p, l) => setParent(sel.id, p, l)} onDelete={del} onClose={() => setSelected(null)} />}
      {runOpen && <RunWindow id={id} dirty={dirty} save={save} onClose={() => setRunOpen(false)} />}
    </div>
  )
}

function useDrag(init: { x: number; y: number }) {
  const [pos, setPos] = useState(init)
  const start = (e: React.MouseEvent) => {
    const ox = e.clientX - pos.x, oy = e.clientY - pos.y
    const mv = (m: MouseEvent) => setPos({ x: Math.max(0, m.clientX - ox), y: Math.max(0, m.clientY - oy) })
    const up = () => { removeEventListener('mousemove', mv); removeEventListener('mouseup', up) }
    addEventListener('mousemove', mv); addEventListener('mouseup', up)
  }
  return { pos, start }
}

function JsonField({ label, value, onValid, rows = 6, hint }: { label: string; value: Json; onValid: (v: Json) => void; rows?: number; hint?: string }) {
  const [text, setText] = useState(JSON.stringify(value ?? {}, null, 2))
  const [err, setErr] = useState('')
  // pick up edits made elsewhere (e.g. the code editor window) without disturbing the user's own typing
  useEffect(() => {
    let cur: unknown; try { cur = JSON.parse(text) } catch { return }
    if (JSON.stringify(cur) !== JSON.stringify(value ?? {})) setText(JSON.stringify(value ?? {}, null, 2))
  }, [value])
  return (
    <label className="fld">{label}{hint && <span className="muted"> {hint}</span>}
      <textarea rows={rows} spellCheck={false} value={text} className={err ? 'bad' : ''} onChange={e => {
        setText(e.target.value)
        try { onValid(JSON.parse(e.target.value)); setErr('') } catch (x: any) { setErr(x.message) }
      }} />
      {err && <span className="error">{err}</span>}
    </label>
  )
}

function ConfigWindow({ node, agent, containers, onChange, onParent, onDelete, onClose }:
  { node: Node<NData>; agent?: AgentDesc; containers: Node<NData>[]; onChange: (fn: (d: Doc) => Doc) => void; onParent: (p: string, lane?: string) => void; onDelete: () => void; onClose: () => void }) {
  const { pos, start } = useDrag({ x: Math.max(260, innerWidth - 460), y: 90 })
  const d = node.data.doc
  const props = agent?.config_schema?.properties ? Object.keys(agent.config_schema.properties).join(', ') : ''
  const parent = containers.find(c => c.id === d._parent)
  const [editing, setEditing] = useState<string | null>(null)
  const codeKeys = Object.keys(CODE_FIELDS).filter(k => typeof d.config?.[k] === 'string' || (agent?.config_schema?.properties && k in agent.config_schema.properties))
  return (
    <>
    <div className="win" style={{ left: pos.x, top: pos.y }}>
      <div className="wh" onMouseDown={start}><b>{d.label || d.id}</b><span className="muted">{d.type}</span><button className="x" onClick={onClose}>×</button></div>
      <div className="wb">
        <label className="fld">Label<input value={d.label ?? ''} onChange={e => onChange(x => ({ ...x, label: e.target.value }))} /></label>
        <JsonField label="Configuration" hint={props ? `(${props}) — use \${prop.x}, \${secret.x}, \${body.x}` : ''} value={d.config} rows={9} onValid={v => onChange(x => ({ ...x, config: v }))} />
        {codeKeys.length > 0 && <div className="row">{codeKeys.map(k => <button key={k} onClick={() => setEditing(k)}>Edit {k}…</button>)}</div>}
        <JsonField label="Map output to properties" hint='{"name": "$.body.field"}' value={d.mapToProperties ?? {}} rows={3} onValid={v => onChange(x => { const { mapToProperties, ...r } = x; return Object.keys(v).length ? { ...r, mapToProperties: v } : r })} />
        <details className="schemas"><summary>Schemas &amp; mock data{d.input_schema || d.output_schema ? ' •' : ''}</summary>
          <SchemaField label="Input schema" value={d.input_schema} onChange={v => onChange(x => { const { input_schema, ...r } = x; return v ? { ...r, input_schema: v } : r })} />
          <SchemaField label="Output schema" value={d.output_schema} onChange={v => onChange(x => { const { output_schema, ...r } = x; return v ? { ...r, output_schema: v } : r })} />
          {d.output_schema && <div className="row"><button onClick={async () => { const r = await api.post('/v1/schemas/mock', d.output_schema); onChange(x => ({ ...x, mock: { ...x.mock, enabled: true, data: r.mock } })) }}>Fill mock from output schema</button></div>}
          <p className="muted">When a schema is set, the task fails with INPUT_SCHEMA / OUTPUT_SCHEMA if the data does not match.</p>
        </details>
        <div className="grid2">
          <label className="fld">Retry attempts<input type="number" min={1} value={d.retry?.max_attempts ?? 1} onChange={e => onChange(x => ({ ...x, retry: { backoff_ms: 500, ...x.retry, max_attempts: +e.target.value } }))} /></label>
          <label className="fld">Timeout (ms)<input type="number" value={d.timeout_ms ?? ''} placeholder="60000" onChange={e => onChange(x => ({ ...x, timeout_ms: e.target.value ? +e.target.value : undefined }))} /></label>
        </div>
        <label className="chk"><input type="checkbox" checked={!!d.mock?.enabled} onChange={e => onChange(x => ({ ...x, mock: { data: {}, ...x.mock, enabled: e.target.checked } }))} /> Use mock data when the run enables mocks</label>
        {d.mock?.enabled && <JsonField label="Mock output body" value={d.mock.data} rows={4} onValid={v => onChange(x => ({ ...x, mock: { ...x.mock, data: v } }))} />}
        {containers.length > 0 && !CONTAINERS.includes(d.type) && (
          <div className="grid2">
            <label className="fld">Inside container<select value={d._parent ?? ''} onChange={e => onParent(e.target.value, d.lane)}><option value="">— top level —</option>{containers.map(c => <option key={c.id} value={c.id}>{c.data.doc.label || c.id}</option>)}</select></label>
            {parent?.data.doc.type === 'flow.try' && <label className="fld">Lane<select value={d.lane ?? 'try'} onChange={e => onParent(parent.id, e.target.value)}><option>try</option><option>catch</option><option>finally</option></select></label>}
          </div>)}
        <div className="row"><button className="danger" onClick={onDelete}>Delete task</button><span className="muted">id: {d.id}</span></div>
      </div>
    </div>
    {editing && <EditorWindow title={`${d.label || d.id} — ${editing}`} language={CODE_FIELDS[editing]} value={String(d.config?.[editing] ?? '')}
      onChange={v => onChange(x => ({ ...x, config: { ...x.config, [editing]: v } }))} onClose={() => setEditing(null)} />}
    </>
  )
}

function SchemaField({ label, value, onChange }: { label: string; value: Json; onChange: (v: Json | undefined) => void }) {
  const [rev, setRev] = useState(0) // remount the text field after the schema is replaced from a sample
  return (
    <div>
      <JsonField key={rev} label={label} value={value ?? {}} rows={5} onValid={v => onChange(v && Object.keys(v).length ? v : undefined)} />
      <div className="row"><button onClick={() => {
        const t = prompt('Paste a sample JSON value to infer the schema from:'); if (!t) return
        try { onChange(inferSchema(JSON.parse(t))); setRev(r => r + 1) } catch (e: any) { alert('Not valid JSON: ' + e.message) }
      }}>Infer from sample…</button>{value && <button onClick={() => { onChange(undefined); setRev(r => r + 1) }}>Clear</button>}</div>
    </div>
  )
}

function EditorWindow({ title, language, value, onChange, onClose }: { title: string; language: string; value: string; onChange: (v: string) => void; onClose: () => void }) {
  const { pos, start } = useDrag({ x: 280, y: 110 })
  const [text, setText] = useState(value)
  return (
    <div className="win wide" style={{ left: pos.x, top: pos.y }}>
      <div className="wh" onMouseDown={start}><b>{title}</b><span className="muted">{language}</span><button className="x" onClick={onClose}>×</button></div>
      <div className="wb">
        <Suspense fallback={<p className="muted">Loading editor…</p>}><CodeEditor value={text} language={language} onChange={v => { setText(v); onChange(v) }} /></Suspense>
        <p className="muted">Scope: <code>body</code>, <code>headers</code>, <code>props</code>, <code>vars</code>, <code>item</code>, <code>log</code>. Changes apply to the task immediately; remember to Save the workflow.</p>
      </div>
    </div>
  )
}

function RunWindow({ id, dirty, save, onClose }: { id: string; dirty: boolean; save: () => Promise<boolean>; onClose: () => void }) {
  const { pos, start } = useDrag({ x: Math.max(260, innerWidth - 460), y: 120 })
  const [body, setBody] = useState('{\n  \n}')
  const [mocks, setMocks] = useState(false)
  const [env, setEnv] = useState('dev')
  const [res, setRes] = useState<Json>(null)
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState('')
  const run = async () => {
    setErr(''); setRes(null)
    let b: Json; try { b = JSON.parse(body || 'null') } catch (e: any) { return setErr('Input is not valid JSON: ' + e.message) }
    setBusy(true)
    try { if (dirty && !(await save())) return; setRes(await api.post(`/v1/workflows/${id}/run`, { body: b, mocks, env, wait: true })) } catch (e: any) { setErr(e.message) } finally { setBusy(false) }
  }
  return (
    <div className="win" style={{ left: pos.x, top: pos.y }}>
      <div className="wh" onMouseDown={start}><b>Run workflow</b><button className="x" onClick={onClose}>×</button></div>
      <div className="wb">
        <label className="fld">Input body (JSON)<textarea rows={6} spellCheck={false} value={body} onChange={e => setBody(e.target.value)} /></label>
        <label className="chk"><input type="checkbox" checked={mocks} onChange={e => setMocks(e.target.checked)} /> Use mock data</label>
        <label className="fld">Environment<select value={env} onChange={e => setEnv(e.target.value)}><option>dev</option><option>test</option><option>prod</option></select></label>
        <div className="row"><button className="primary" disabled={busy} onClick={run}>{busy ? 'Running…' : 'Run now'}</button></div>
        {err && <p className="error">{err}</p>}
        {res && <div><p><span className={'badge ' + res.status}>{res.status}</span> <a href={`#/executions/${res.execution_id}`}>Open execution</a></p>
          <pre>{JSON.stringify(res.error ?? res.output, null, 2)}</pre></div>}
      </div>
    </div>
  )
}
