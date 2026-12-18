import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { ReactFlow, ReactFlowProvider, Background, Controls, MiniMap, Handle, Position, addEdge, useNodesState, useEdgesState, useReactFlow,
  type Connection, type Edge, type Node, type NodeProps } from '@xyflow/react'
import { api, ApiError, type AgentDesc, type Connection as Conn, type Json } from '../api'
import { RefText } from '../expr/RefText'
import { buildSuggestions, setSuggestions } from '../expr/refs'
import { MapperWindow } from './Mapper'
import { kindsFor, template } from './Connections'
import { go } from '../App'
import { WinHead, useDrag } from './win'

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
const CONTAINERS = ['flow.loop', 'flow.split', 'flow.try', 'flow.parallel']
const catColor: Record<string, string> = { Triggers: '#2f9e44', 'Flow control': '#7048e8', Data: '#1971c2', 'API calls': '#e8590c', 'AI & Agents': '#c2255c', Connectors: '#0c8599', 'Mock & Test': '#868e96' }

type Doc = Json
interface NData extends Record<string, unknown> { doc: Doc; cat: string; issue?: { level: string; text: string } }

function AgentNode({ data, selected }: NodeProps<Node<NData>>) {
  const d = data.doc
  return (
    <div className={'fnode' + (selected ? ' sel' : '') + (d._parent ? ' child' : '') + (d.mock?.enabled ? ' mocked' : '')} style={{ borderLeftColor: catColor[data.cat] ?? '#868e96' }}>
      {!d.type.startsWith('trigger.') && <Handle type="target" position={Position.Left} />}
      {data.issue && <span className={data.issue.level === 'error' ? 'badge-err' : 'badge-warn'} title={data.issue.text}>{data.issue.level === 'error' ? '!' : '?'}</span>}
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
  const [issuesOpen, setIssuesOpen] = useState(false) // the list opens on Validate; badges on tasks are always live
  const [winOpen, setWinOpen] = useState(false) // config window of the selected task (double-click opens it)
  const [versionsOpen, setVersionsOpen] = useState(false)
  const [codeOpen, setCodeOpen] = useState(false)
  const [filter, setFilter] = useState('')
  const hist = useRef<{ stack: string[]; i: number; applying: boolean }>({ stack: [], i: -1, applying: false })
  const clip = useRef<Doc | null>(null)
  const rf = useReactFlow()
  const cats = useMemo(() => Object.fromEntries(agents.map(a => [a.type_id, a.category])), [agents])
  const counter = useRef(1)
  const etag = useRef<string | undefined>(undefined) // version of the saved draft this editor started from
  const [variables, setVariables] = useState<Json[]>([])
  const [samples, setSamples] = useState<Record<string, Json>>({})
  const [conns, setConns] = useState<Conn[]>([])
  const [mapperOpen, setMapperOpen] = useState(false)
  const loadRefs = () => {
    api.get('/v1/variables').then(r => setVariables(r.items)).catch(() => {})
    api.get(`/v1/workflows/${id}/samples`).then(r => setSamples(r.nodes ?? {})).catch(() => {})
    api.get('/v1/connections').then(r => setConns(r.items)).catch(() => {})
  }

  useEffect(() => {
    Promise.all([api.get('/v1/agents'), api.get('/v1/workflows/' + id)]).then(([a, w]) => {
      setAgents(a.items)
      const c = Object.fromEntries(a.items.map((x: AgentDesc) => [x.type_id, x.category]))
      load(w.draft, c)
      etag.current = w.etag
      hist.current = { stack: [JSON.stringify(w.draft)], i: 0, applying: false }
      counter.current = w.draft.nodes.length + 1
    }).catch(e => setMsg({ ok: false, text: e.message }))
    loadRefs()
  }, [id])

  // `${` suggestions for every expression field and code editor of this workflow
  const propNames = useMemo(() => {
    const p = new Set<string>(Object.keys(base.properties ?? {}))
    for (const n of nodes) {
      for (const k of Object.keys(n.data.doc.mapToProperties ?? {})) p.add(k)
      if (n.data.doc.type === 'data.setprop' && typeof n.data.doc.config?.name === 'string') p.add(n.data.doc.config.name)
    }
    return [...p]
  }, [base.properties, nodes])
  useEffect(() => {
    const firstInput = Object.values(samples).find(x => x?.input !== undefined)?.input
    const trigger = nodes.find(n => n.data.doc.type.startsWith('trigger.'))
    setSuggestions(buildSuggestions({ variables, workflowId: id, tasks: nodes.map(n => n.id), props: propNames,
      body: (trigger && samples[trigger.id]?.output) ?? firstInput, taskOutputs: Object.fromEntries(Object.entries(samples).map(([k, v]) => [k, v?.output])) }))
  }, [variables, samples, propNames, nodes.length, id])
  const createVariable = async (ref: string) => {
    const [kind, name] = ref.split('.')
    const value = prompt(kind === 'secret' ? `Value of the new secret ${name}:` : `Value of the new ${kind === 'var' ? 'workflow' : 'global'} variable ${name}:`, '')
    if (value === null) throw new Error('cancelled')
    let v: Json = value; if (kind !== 'secret') { try { v = JSON.parse(value) } catch { /* text */ } }
    await api.post('/v1/variables', { id: '', name, scope: kind === 'var' ? id : 'global', secure: kind === 'secret', value: v })
    api.get('/v1/variables').then(r => setVariables(r.items))
  }

  const mark = () => setDirty(true)
  const load = (draft: Doc, c: Record<string, string> = cats) => {
    const f = toFlow(draft, c)
    setBase(draft); setNodes(f.nodes); setEdges(f.edges)
  }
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
  // undo history: a snapshot of the design shortly after each change
  useEffect(() => {
    if (!base.nodes) return
    const t = window.setTimeout(() => {
      const h = hist.current
      if (h.applying) { h.applying = false; return }
      const snap = JSON.stringify(toDoc(base, nodes, edges))
      if (snap !== h.stack[h.i]) { h.stack = [...h.stack.slice(0, h.i + 1), snap].slice(-100); h.i = h.stack.length - 1 }
    }, 300)
    return () => clearTimeout(t)
  }, [base, nodes, edges])
  const travel = (step: number) => {
    const h = hist.current, j = h.i + step
    if (j < 0 || j >= h.stack.length) return
    h.i = j; h.applying = true; load(JSON.parse(h.stack[j])); mark()
  }
  // live validation of the unsaved design
  useEffect(() => {
    if (!base.nodes) return
    const t = window.setTimeout(() => api.post(`/v1/workflows/${id}/validate`, doc()).then(r => setIssues(r.issues)).catch(() => {}), 600)
    return () => clearTimeout(t)
  }, [base, nodes.length, edges.length, nodes.map(n => JSON.stringify(n.data.doc.config)).join()])
  const nodeIssues = useMemo(() => {
    const m: Record<string, { level: string; text: string }> = {}
    for (const i of issues) if (i.node && (!m[i.node] || i.level === 'error')) m[i.node] = { level: i.level, text: i.message }
    return m
  }, [issues])
  const shownNodes = useMemo(() => nodes.map(n => nodeIssues[n.id] || n.data.issue ? { ...n, data: { ...n.data, issue: nodeIssues[n.id] } } : n), [nodes, nodeIssues])
  // keyboard: Esc closes windows, Delete removes the selected task or arrow, Ctrl+Z / Ctrl+Y undo and redo, Ctrl+C / Ctrl+V copy a task
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement
      const typing = t.closest('input, textarea, select, .monaco-editor') != null
      if (e.key === 'Escape' && !t.closest('.monaco-editor')) { if (mapperOpen) { setMapperOpen(false); return } setWinOpen(false); setVersionsOpen(false); setCodeOpen(false); setRunOpen(false); return }
      const mod = e.ctrlKey || e.metaKey
      if (mod && e.key.toLowerCase() === 's') { e.preventDefault(); save(); return } // also while typing in a field
      if (typing) return
      if ((e.key === 'Delete' || e.key === 'Backspace') && selected) { e.preventDefault(); del() }
      else if ((e.key === 'Delete' || e.key === 'Backspace') && edges.some(x => x.selected)) { e.preventDefault(); setEdges(es => es.filter(x => !x.selected)); mark() }
      else if (mod && e.key.toLowerCase() === 'z') { e.preventDefault(); travel(e.shiftKey ? 1 : -1) }
      else if (mod && e.key.toLowerCase() === 'y') { e.preventDefault(); travel(1) }
      else if (mod && e.key.toLowerCase() === 'c' && selected) { const n = nodes.find(x => x.id === selected); if (n) clip.current = { ...n.data.doc, x: n.position.x, y: n.position.y } }
      else if (mod && e.key.toLowerCase() === 'v' && clip.current) {
        const c = clip.current, nid = `${c.type.split('.').pop()}_${counter.current++}`
        const { _parent, children, ...rest } = c
        setNodes(ns => [...ns, { id: nid, type: 'agent', position: { x: (c.x ?? 100) + 40, y: (c.y ?? 100) + 40 }, data: { cat: cats[c.type] ?? 'Flow control', doc: { ...rest, id: nid, children: CONTAINERS.includes(c.type) ? [] : undefined } } }])
        setSelected(nid); mark()
      }
    }
    addEventListener('keydown', onKey); return () => removeEventListener('keydown', onKey)
  })
  // Saves with If-Match, so a draft changed meanwhile (another tab or user) is not overwritten without asking.
  const save = async (force = false): Promise<boolean> => {
    try {
      const r = await api.put('/v1/workflows/' + id, doc(), etag.current && !force ? { 'if-match': etag.current } : undefined)
      etag.current = r.etag; setDirty(false); setMsg({ ok: true, text: 'Saved' }); return true
    } catch (e: any) {
      if (e instanceof ApiError && e.status === 412) {
        if (confirm('Someone else saved this workflow after you opened it.\n\nOK: overwrite their changes with yours.\nCancel: keep their version (your unsaved changes are discarded).')) return save(true)
        const w = await api.get('/v1/workflows/' + id); load(w.draft); etag.current = w.etag; setDirty(false); setMsg({ ok: true, text: 'Reloaded the saved version' }); return false
      }
      setMsg({ ok: false, text: e.message }); return false
    }
  }
  const validate = async () => { if (!(await save())) return; const r = await api.post(`/v1/workflows/${id}/validate`); setIssues(r.issues); setIssuesOpen(true); setMsg({ ok: r.valid, text: r.valid ? 'Valid' : `${r.issues.filter((i: Json) => i.level === 'error').length} error(s)` }) }
  const publish = async () => { if (!(await save())) return; try { const r = await api.post(`/v1/workflows/${id}/publish`, {}); setMsg({ ok: true, text: r.unchanged ? `No changes since v${r.version}` : `Published v${r.version}` }) } catch (e: any) { setMsg({ ok: false, text: e.message }) } }

  const sel = nodes.find(n => n.id === selected)
  const containers = nodes.filter(n => CONTAINERS.includes(n.data.doc.type) && n.id !== selected)
  const groups = useMemo(() => {
    const g: Record<string, AgentDesc[]> = {}, f = filter.trim().toLowerCase()
    for (const a of agents) if (!f || (a.label + ' ' + a.type_id + ' ' + a.description).toLowerCase().includes(f)) (g[a.category] ??= []).push(a)
    return g
  }, [agents, filter])

  return (
    <div className="designer">
      <aside className="palette">
        <h3>Agents</h3>
        <input className="search" placeholder="Search agents…" value={filter} onChange={e => setFilter(e.target.value)} />
        {Object.keys(groups).length === 0 && <p className="muted">No agent matches “{filter}”.</p>}
        {Object.entries(groups).map(([cat, list]) => (
          <details key={cat + (filter ? ':f' : '')} open={!!filter || ['Triggers', 'Flow control', 'Data', 'API calls'].includes(cat)}>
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
          <button onClick={() => travel(-1)} title="Undo (Ctrl+Z)">↶</button><button onClick={() => travel(1)} title="Redo (Ctrl+Y)">↷</button>
          <button onClick={() => setCodeOpen(true)} title="Edit the design as JSON">JSON</button>
          <button onClick={() => setVersionsOpen(true)}>Versions</button>
          <button onClick={() => save()} title="Ctrl+S">Save</button><button onClick={validate}>Validate</button><button onClick={publish}>Publish</button>
          <button className="primary" onClick={() => setRunOpen(true)}>Run</button>
          <button onClick={() => go('workflows')}>Close</button>
        </div>
        <div className="flow" onDragOver={e => e.preventDefault()} onDrop={onDrop}>
          <ReactFlow nodes={shownNodes} edges={edges} nodeTypes={nodeTypes} fitView
            onNodesChange={c => { onNodesChange(c); if ((Array.isArray(c) ? (c as unknown as any[]) : []).some(x => x.type === "position" && x.dragging === false)) mark() }}
            onEdgesChange={c => { onEdgesChange(c); if ((Array.isArray(c) ? (c as unknown as any[]) : []).some(x => x.type === "remove")) mark() }}
            onConnect={onConnect} onNodeClick={(_, n) => { setSelected(n.id); if (n.id !== selected) setWinOpen(false) }} onNodeDoubleClick={(_, n) => { setSelected(n.id); setWinOpen(true) }}
            onPaneClick={() => { setSelected(null); setWinOpen(false) }} zoomOnDoubleClick={false}
            onEdgeClick={() => { setSelected(null); setWinOpen(false) }}
            onEdgeDoubleClick={(_, e) => { const l = prompt('Edge label (e.g. true / false)', (e.label as string) ?? ''); if (l !== null) { setEdges(es => es.map(x => x.id === e.id ? { ...x, label: l || undefined } : x)); mark() } }}
            deleteKeyCode={null}>
            <Background /><Controls /><MiniMap pannable zoomable />
          </ReactFlow>
          {issuesOpen && issues.length > 0 && <div className="issues"><b>Validation</b><button className="x" onClick={() => setIssuesOpen(false)}>×</button>
            {issues.map((i, k) => <div key={k} className={i.level}>{i.node ? <a onClick={() => { setSelected(i.node); setWinOpen(true) }}>{i.node}</a> : null} {i.message}</div>)}</div>}
        </div>
      </div>
      {sel && winOpen && <ConfigWindow key={sel.id} node={sel} agent={agents.find(a => a.type_id === sel.data.doc.type)} containers={containers}
        conns={conns} onCreateVariable={createVariable} onMapper={() => { loadRefs(); setMapperOpen(true) }}
        onChange={fn => updateNode(sel.id, fn)} onParent={(p, l) => setParent(sel.id, p, l)} onDelete={del} onClose={() => { setWinOpen(false); setMapperOpen(false) }} />}
      {sel && winOpen && mapperOpen && <MapperWindow key={'m' + sel.id} workflowId={id} node={sel.data.doc} agent={agents.find(a => a.type_id === sel.data.doc.type)}
        tasks={nodes.map(n => ({ id: n.id, label: n.data.doc.label || n.id }))} onChange={fn => updateNode(sel.id, fn)} onClose={() => setMapperOpen(false)} />}
      {versionsOpen && <VersionsWindow id={id} dirty={dirty} onRestore={d => { load(d); setDirty(false); setMsg({ ok: true, text: 'Draft restored' }) }} onClose={() => setVersionsOpen(false)} />}
      {codeOpen && <CodeWindow doc={doc()} onApply={d => { load(d); mark() }} onClose={() => setCodeOpen(false)} />}
      {runOpen && <RunWindow id={id} dirty={dirty} save={save} onClose={() => setRunOpen(false)} />}
    </div>
  )
}

function JsonField({ label, value, onValid, rows = 6, hint, onCreateVariable }: { label: string; value: Json; onValid: (v: Json) => void; rows?: number; hint?: string; onCreateVariable?: (ref: string) => Promise<void> }) {
  const [text, setText] = useState(JSON.stringify(value ?? {}, null, 2))
  const [err, setErr] = useState('')
  // pick up edits made elsewhere (e.g. the code editor window) without disturbing the user's own typing
  useEffect(() => {
    let cur: unknown; try { cur = JSON.parse(text) } catch { return }
    if (JSON.stringify(cur) !== JSON.stringify(value ?? {})) setText(JSON.stringify(value ?? {}, null, 2))
  }, [value])
  return (
    <label className="fld">{label}{hint && <span className="muted"> {hint}</span>}
      <RefText multiline rows={rows} value={text} className={err ? 'bad' : ''} onCreateVariable={onCreateVariable} onChange={v => {
        setText(v)
        try { onValid(JSON.parse(v)); setErr('') } catch (x: any) { setErr(x.message) }
      }} />
      {err && <span className="error">{err}</span>}
    </label>
  )
}

function ConfigWindow({ node, agent, containers, conns, onCreateVariable, onMapper, onChange, onParent, onDelete, onClose }:
  { node: Node<NData>; agent?: AgentDesc; containers: Node<NData>[]; conns: Conn[]; onCreateVariable: (ref: string) => Promise<void>; onMapper: () => void
    onChange: (fn: (d: Doc) => Doc) => void; onParent: (p: string, lane?: string) => void; onDelete: () => void; onClose: () => void }) {
  const { pos, start, max, toggle, cls } = useDrag({ x: Math.max(260, innerWidth - 460), y: 90 })
  const d = node.data.doc
  const props = agent?.config_schema?.properties ? Object.keys(agent.config_schema.properties).join(', ') : ''
  const parent = containers.find(c => c.id === d._parent)
  const [editing, setEditing] = useState<string | null>(null)
  const kinds = kindsFor(d.type)
  const usesConn = kinds.length > 0 || typeof d.config?.connection === 'string'
  const fitting = conns.filter(c => kinds.length === 0 || kinds.includes(c.kind) || c.kind === 'generic')
  const codeKeys = Object.keys(CODE_FIELDS).filter(k => typeof d.config?.[k] === 'string' || (agent?.config_schema?.properties && k in agent.config_schema.properties))
  return (
    <>
    <div className={'win' + cls} style={{ left: pos.x, top: pos.y }}>
      <WinHead title={d.label || d.id} sub={d.type} max={max} onMax={toggle} start={start} onClose={onClose} />
      <div className="wb">
        <label className="fld">Label<input value={d.label ?? ''} onChange={e => onChange(x => ({ ...x, label: e.target.value }))} /></label>
        {usesConn && <label className="fld">Connection<select value={d.config?.connection ?? ''} onChange={e => onChange(x => { const { connection, ...c } = x.config ?? {}; return { ...x, config: e.target.value ? { ...c, connection: e.target.value } : c } })}>
          <option value="">— none: settings below —</option>
          {fitting.map(c => <option key={c.id} value={c.name}>{c.name} ({template(c.kind).label})</option>)}
          {d.config?.connection && !conns.some(c => c.name === d.config.connection) && <option value={d.config.connection}>{d.config.connection} (missing)</option>}
        </select>{fitting.length === 0 && <span className="muted"> No connection of a matching kind yet: <a href="#/connections">add one</a>.</span>}</label>}
        <JsonField label="Configuration" hint={props ? `(${props}) — type \${ for properties, variables and fields` : ''} value={d.config} rows={9} onCreateVariable={onCreateVariable} onValid={v => onChange(x => ({ ...x, config: v }))} />
        <div className="row">{codeKeys.map(k => <button key={k} onClick={() => setEditing(k)}>Edit {k}…</button>)}
          {!d.type.startsWith('trigger.') && !CONTAINERS.includes(d.type) && <button onClick={onMapper} title="Link input fields to settings, and output fields to properties">Map data…</button>}</div>
        <JsonField label="Map output to properties" hint='{"name": "$.body.field"}' value={d.mapToProperties ?? {}} rows={3} onCreateVariable={onCreateVariable} onValid={v => onChange(x => { const { mapToProperties, ...r } = x; return Object.keys(v).length ? { ...r, mapToProperties: v } : r })} />
        <details className="schemas"><summary>Schemas &amp; mock data{d.input_schema || d.output_schema ? ' •' : ''}</summary>
          <SchemaField label="Input schema" value={d.input_schema} onChange={v => onChange(x => { const { input_schema, ...r } = x; return v ? { ...r, input_schema: v } : r })} />
          <SchemaField label="Output schema" value={d.output_schema} onChange={v => onChange(x => { const { output_schema, ...r } = x; return v ? { ...r, output_schema: v } : r })} />
          {d.output_schema && <div className="row"><button onClick={async () => { const r = await api.post('/v1/schemas/mock', d.output_schema); onChange(x => ({ ...x, mock: { ...x.mock, enabled: true, data: r.mock } })) }}>Fill mock from output schema</button></div>}
          <p className="muted">When a schema is set, the task fails with INPUT_SCHEMA / OUTPUT_SCHEMA if the data does not match.</p>
        </details>
        <div className="grid2">
          <label className="fld">Retry attempts<input type="number" min={1} value={d.retry?.max_attempts ?? 1} onChange={e => onChange(x => ({ ...x, retry: { backoff_ms: 500, ...x.retry, max_attempts: +e.target.value } }))} /></label>
          <label className="fld">Timeout (ms)<input type="number" value={d.timeout_ms ?? ''} placeholder="60000" onChange={e => onChange(x => ({ ...x, timeout_ms: e.target.value ? +e.target.value : undefined }))} /></label>
          {(d.retry?.max_attempts ?? 1) > 1 && <>
            <label className="fld">Wait between tries (ms)<input type="number" min={0} value={d.retry?.backoff_ms ?? 500} onChange={e => onChange(x => ({ ...x, retry: { ...x.retry, backoff_ms: +e.target.value } }))} /></label>
            <label className="fld">Backoff<select value={d.retry?.backoff ?? 'fixed'} onChange={e => onChange(x => ({ ...x, retry: { ...x.retry, backoff: e.target.value === 'fixed' ? undefined : e.target.value } }))}><option>fixed</option><option>exponential</option><option>jitter</option></select></label>
          </>}
          <label className="fld">Circuit breaker after<input type="number" min={0} placeholder="off" value={d.circuit?.threshold ?? ''} onChange={e => onChange(x => { const { circuit, ...r } = x; return e.target.value && +e.target.value > 0 ? { ...r, circuit: { cooldown_ms: 30000, ...circuit, threshold: +e.target.value } } : r })} /></label>
          {d.circuit && <label className="fld">Circuit cool-down (ms)<input type="number" min={0} value={d.circuit.cooldown_ms ?? 30000} onChange={e => onChange(x => ({ ...x, circuit: { ...x.circuit, cooldown_ms: +e.target.value } }))} /></label>}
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
    {editing && <EditorWindow title={`${d.label || d.id} — ${editing}`} field={editing} language={CODE_FIELDS[editing]} value={String(d.config?.[editing] ?? '')}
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

function EditorWindow({ title, language, field, value, onChange, onClose }: { title: string; language: string; field?: string; value: string; onChange: (v: string) => void; onClose: () => void }) {
  const { pos, start, max, toggle, cls } = useDrag({ x: 280, y: 110 })
  const [text, setText] = useState(value)
  const testLang = field === 'expression' ? 'jsonata' : language === 'javascript' ? 'javascript' : null
  const [sample, setSample] = useState('{\n  \n}')
  const [out, setOut] = useState<Json>(null)
  const test = async () => {
    let body: Json; try { body = JSON.parse(sample || 'null') } catch (e: any) { return setOut({ ok: false, error: 'Sample body is not valid JSON: ' + e.message }) }
    setOut(await api.post('/v1/scripts/test', { language: testLang, code: text, body, item: body }).catch((e: any) => ({ ok: false, error: e.message })))
  }
  return (
    <div className={'win wide' + cls} style={{ left: pos.x, top: pos.y }}>
      <WinHead title={title} sub={testLang ?? language} max={max} onMax={toggle} start={start} onClose={onClose} />
      <div className="wb">
        <Suspense fallback={<p className="muted">Loading editor…</p>}><CodeEditor value={text} language={language} onChange={v => { setText(v); onChange(v) }} /></Suspense>
        <p className="muted">Scope: <code>body</code>, <code>headers</code>, <code>props</code>, <code>vars</code>, <code>item</code>, <code>log</code>. Changes apply to the task immediately; remember to Save the workflow.</p>
        {testLang && <div className="testpane">
          <label className="fld">Sample body (JSON)<textarea rows={6} spellCheck={false} value={sample} onChange={e => setSample(e.target.value)} /></label>
          <div><div className="row"><button className="primary" onClick={test}>Test</button>{out && <span className="muted">{Math.round((out.ms ?? 0) * 10) / 10} ms</span>}</div>
            {out && (out.ok ? <pre>{JSON.stringify(out.value, null, 2)}</pre> : <p className="error">{out.error}</p>)}
            {out?.logs?.length > 0 && <pre>{out.logs.map((l: Json) => `${l.level} ${l.message}`).join('\n')}</pre>}</div>
        </div>}
      </div>
    </div>
  )
}

function VersionsWindow({ id, dirty, onRestore, onClose }: { id: string; dirty: boolean; onRestore: (d: Doc) => void; onClose: () => void }) {
  const { pos, start, max, toggle, cls } = useDrag({ x: Math.max(260, innerWidth - 520), y: 100 })
  const [items, setItems] = useState<Json[]>([])
  const [diff, setDiff] = useState<{ v: number; d: Json } | null>(null)
  const [err, setErr] = useState('')
  useEffect(() => { api.get(`/v1/workflows/${id}/versions`).then(r => setItems([...r.items].reverse())).catch(e => setErr(e.message)) }, [id])
  const compare = async (v: number) => setDiff({ v, d: await api.get(`/v1/workflows/${id}/diff?from=${v}&to=0`) })
  const restore = async (v: number) => {
    if (!confirm(`Replace the draft with version ${v}?${dirty ? ' Unsaved changes will be lost.' : ''}`)) return
    try { const r = await api.post(`/v1/workflows/${id}/versions/${v}/restore`); onRestore(r.draft) } catch (e: any) { setErr(e.message) }
  }
  return (
    <div className={'win' + cls} style={{ left: pos.x, top: pos.y }}>
      <WinHead title="Versions" max={max} onMax={toggle} start={start} onClose={onClose} />
      <div className="wb">
        {err && <p className="error">{err}</p>}
        {items.length === 0 ? <p className="empty">Nothing published yet. Publish to create version 1.</p> : <div className="vers">
          {items.map(v => <div key={v.version} className="v"><span className="chip">v{v.version}</span><span className="muted">{new Date(v.published_at).toLocaleString()}</span>
            <span className="grow">{v.note}</span><button onClick={() => compare(v.version)}>Compare with draft</button><button onClick={() => restore(v.version)}>Restore</button></div>)}
        </div>}
        {diff && <div className="card"><b>Draft compared with v{diff.v}{dirty ? ' (saved draft)' : ''}</b>
          <p>Added: {diff.d.nodes.added.join(', ') || '—'} · Removed: {diff.d.nodes.removed.join(', ') || '—'} · Changed: {diff.d.nodes.changed.join(', ') || '—'}</p>
          <p className="muted">{diff.d.edges.added.length} connection(s) added, {diff.d.edges.removed.length} removed{diff.d.properties_changed ? ' · workflow properties changed' : ''}</p></div>}
      </div>
    </div>
  )
}

function CodeWindow({ doc, onApply, onClose }: { doc: Doc; onApply: (d: Doc) => void; onClose: () => void }) {
  const { pos, start, max, toggle, cls } = useDrag({ x: 260, y: 90 })
  const [text, setText] = useState(JSON.stringify(doc, null, 2))
  const [err, setErr] = useState('')
  const apply = () => {
    try { const d = JSON.parse(text); if (!Array.isArray(d.nodes)) throw new Error('the design needs a "nodes" list'); setErr(''); onApply(d) } catch (e: any) { setErr(e.message) }
  }
  return (
    <div className={'win wide' + cls} style={{ left: pos.x, top: pos.y }}>
      <WinHead title="Design as JSON" max={max} onMax={toggle} start={start} onClose={onClose} />
      <div className="wb">
        <Suspense fallback={<p className="muted">Loading editor…</p>}><CodeEditor value={text} language="json" onChange={setText} /></Suspense>
        {err && <p className="error">{err}</p>}
        <div className="row"><button className="primary" onClick={apply}>Apply to diagram</button><button onClick={() => setText(JSON.stringify(doc, null, 2))}>Reload from diagram</button></div>
      </div>
    </div>
  )
}

function RunWindow({ id, dirty, save, onClose }: { id: string; dirty: boolean; save: () => Promise<boolean>; onClose: () => void }) {
  const { pos, start, max, toggle, cls } = useDrag({ x: Math.max(260, innerWidth - 460), y: 120 })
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
    <div className={'win' + cls} style={{ left: pos.x, top: pos.y }}>
      <WinHead title="Run workflow" max={max} onMax={toggle} start={start} onClose={onClose} />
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
