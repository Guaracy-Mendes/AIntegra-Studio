import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { api, type AgentDesc, type Json } from '../api'
import { RefText } from '../expr/RefText'
import { kind, samplePaths } from '../expr/refs'
import { WinHead, useDrag } from './win'

/**
 * Visual mapper (FE-14). Request side: drag a field of the sample input (or of an earlier task's output) onto a task
 * setting, or onto a field of the new body for a Map task; the link writes `${body.path}`. Response side: drag a field
 * of the task's output onto a property name; the link writes `$.body.path` into "map output to properties".
 * Each link stays an editable expression (with `${` completion), can get a default or a type conversion, and the
 * preview resolves it against the sample data on the server, with secrets masked.
 */

type Rows = { key: string; value: Json }[]
interface Source { ref: string; label: string; type: string; sample: Json; depth: number }

const flatten = (o: Json, prefix = ''): Rows => {
  if (o === null || typeof o !== 'object' || Array.isArray(o) || (prefix && Object.keys(o).length === 0)) return prefix ? [{ key: prefix, value: o }] : []
  return Object.entries(o).flatMap(([k, v]) => flatten(v, prefix ? `${prefix}.${k}` : k))
}
function unflatten(rows: Rows): Json {
  const out: Json = {}
  for (const { key, value } of rows) {
    const ks = key.split('.'); let cur = out
    for (const k of ks.slice(0, -1)) { if (typeof cur[k] !== 'object' || cur[k] === null) cur[k] = {}; cur = cur[k] }
    cur[ks[ks.length - 1]] = value
  }
  return out
}
const toText = (v: Json) => typeof v === 'string' ? v : v === undefined ? '' : JSON.stringify(v)
function fromText(t: string): Json {
  if (/^\s*(-?\d+(\.\d+)?|true|false|null|\{[\s\S]*\}|\[[\s\S]*\])\s*$/.test(t)) { try { return JSON.parse(t) } catch { /* keep text */ } }
  return t
}
/** `${body.a.b}` → `body.a.b` in the script scope, for the type conversions. */
function jsPath(expr: string): string | null {
  const m = /^\$\{\s*([\w.[\]]+)\s*\}$/.exec(expr.trim())
  if (!m) return null
  const r = m[1]
  if (r === 'body' || r.startsWith('body.') || r.startsWith('body[') || r === 'item' || r.startsWith('item.')) return r
  if (r.startsWith('prop.')) return 'props.' + r.slice(5)
  if (r.startsWith('var.')) return 'vars.' + r.slice(4)
  return null
}
const short = (v: Json) => { const s = v === undefined ? '' : typeof v === 'string' ? JSON.stringify(v) : JSON.stringify(v); return s.length > 40 ? s.slice(0, 39) + '…' : s }

/** Settings that are code or wiring, not data to map. */
const SKIP = new Set(['connection', 'script', 'condition', 'expression', 'mode', 'operation', 'method', 'children', 'max_iterations', 'concurrency'])

export function MapperWindow({ workflowId, node, agent, tasks, onChange, onClose }: {
  workflowId: string; node: Json; agent?: AgentDesc; tasks: { id: string; label: string }[]; onChange: (fn: (d: Json) => Json) => void; onClose: () => void
}) {
  const { pos, start, max, toggle, cls } = useDrag({ x: 220, y: 70 })
  const [tab, setTab] = useState<'request' | 'response'>('request')
  const [samples, setSamples] = useState<Record<string, Json>>({})
  const [srcKey, setSrcKey] = useState('input') // input | task:<id> | paste
  const [pasted, setPasted] = useState('{\n  \n}')
  const [respPasted, setRespPasted] = useState('')
  const [picked, setPicked] = useState<string | null>(null) // click-to-link: the source chosen first
  const [preview, setPreview] = useState<Record<string, { value?: Json; error?: string }>>({})
  const [newKey, setNewKey] = useState('')
  const isMap = node.type === 'data.map'

  useEffect(() => { api.get(`/v1/workflows/${workflowId}/samples`).then(r => setSamples(r.nodes ?? {})).catch(() => {}) }, [workflowId])
  useEffect(() => { if (!samples[node.id]?.input && srcKey === 'input' && Object.keys(samples).length) setSrcKey(Object.keys(samples).some(k => k !== node.id) ? `task:${Object.keys(samples).find(k => k !== node.id)}` : 'paste') }, [samples])

  // ---- sources ----
  const pastedValue = useMemo(() => { try { return JSON.parse(pasted || 'null') } catch { return undefined } }, [pasted])
  const inputSample: Json = srcKey === 'input' ? samples[node.id]?.input : srcKey === 'paste' ? pastedValue : samples[srcKey.slice(5)]?.output
  const respSample: Json = useMemo(() => {
    if (respPasted.trim()) { try { return JSON.parse(respPasted) } catch { return undefined } }
    return samples[node.id]?.output ?? node.mock?.data
  }, [respPasted, samples, node])
  const sources: Source[] = useMemo(() => {
    if (tab === 'response') return samplePaths(respSample).map(p => ({ ref: '$.body.' + p.path, label: p.path, type: p.type, sample: p.sample, depth: (p.path.match(/[.[]/g) ?? []).length }))
    const root = srcKey.startsWith('task:') ? `task.${srcKey.slice(5)}.output` : 'body'
    const list: Source[] = samplePaths(inputSample).map(p => ({ ref: `\${${root}${p.path.startsWith('[') ? '' : '.'}${p.path}}`, label: p.path, type: p.type, sample: p.sample, depth: (p.path.match(/[.[]/g) ?? []).length }))
    return [{ ref: `\${${root}}`, label: root === 'body' ? 'whole body' : `whole output of ${srcKey.slice(5)}`, type: kind(inputSample), sample: inputSample, depth: -1 }, ...list]
  }, [tab, inputSample, respSample, srcKey])

  // ---- targets ----
  const reqRows: Rows = useMemo(() => {
    if (isMap) return flatten(node.config?.mapping ?? {})
    const have = flatten(node.config ?? {}).filter(r => !SKIP.has(r.key.split('.')[0]))
    const schemaKeys = Object.keys(agent?.config_schema?.properties ?? {}).filter(k => !SKIP.has(k) && !have.some(r => r.key === k || r.key.startsWith(k + '.')))
    return [...have, ...schemaKeys.map(k => ({ key: k, value: undefined }))]
  }, [node.config, isMap, agent])
  const [extraResp, setExtraResp] = useState<string[]>([])
  const respRows: Rows = useMemo(() => {
    const m = node.mapToProperties ?? {}
    return [...Object.entries(m).map(([key, value]) => ({ key, value })), ...extraResp.filter(k => !(k in m)).map(k => ({ key: k, value: undefined }))]
  }, [node.mapToProperties, extraResp])
  const rows = tab === 'request' ? reqRows : respRows

  const setRow = (key: string, value: Json) => {
    if (tab === 'response') {
      onChange(d => { const m = { ...(d.mapToProperties ?? {}) }; if (value === undefined || value === '') delete m[key]; else m[key] = value; const { mapToProperties, ...r } = d; return Object.keys(m).length ? { ...r, mapToProperties: m } : r })
      return
    }
    if (isMap) {
      const next = reqRows.some(r => r.key === key) ? reqRows.map(r => r.key === key ? { key, value } : r) : [...reqRows, { key, value }]
      onChange(d => ({ ...d, config: { ...d.config, mapping: unflatten(next.filter(r => r.value !== undefined && r.value !== '')) } }))
      return
    }
    onChange(d => {
      const cfg = structuredClone(d.config ?? {})
      const ks = key.split('.'); let cur = cfg
      for (const k of ks.slice(0, -1)) { if (typeof cur[k] !== 'object' || cur[k] === null) cur[k] = {}; cur = cur[k] }
      if (value === undefined || value === '') delete cur[ks[ks.length - 1]]; else cur[ks[ks.length - 1]] = value
      return { ...d, config: cfg }
    })
  }
  const link = (target: string, ref: string) => { setRow(target, ref); setPicked(null) }
  const addTarget = () => {
    const k = newKey.trim(); if (!k) return
    if (tab === 'response') setExtraResp(x => [...x, k])
    else setRow(k, picked ?? '')
    setNewKey(''); setPicked(null)
  }

  // ---- live preview (request side: resolved on the server; response side: the JSON path on the sample) ----
  useEffect(() => {
    if (tab === 'response') {
      const out: Record<string, { value?: Json; error?: string }> = {}
      for (const r of respRows) if (typeof r.value === 'string') out[r.key] = { value: pathValue({ body: respSample }, r.value) }
      setPreview(out); return
    }
    const values = Object.fromEntries(reqRows.filter(r => r.value !== undefined).map(r => [r.key, r.value]))
    if (!Object.keys(values).length) { setPreview({}); return }
    const taskOut = Object.fromEntries(Object.entries(samples).map(([k, v]) => [k, v?.output]))
    const body = srcKey.startsWith('task:') ? samples[node.id]?.input ?? null : inputSample ?? null
    const t = window.setTimeout(() => api.post('/v1/expressions/preview', { workflow_id: workflowId, body, item: body, tasks: taskOut, values }).then(r => setPreview(r.values)).catch(() => {}), 350)
    return () => clearTimeout(t)
  }, [tab, reqRows, respRows, inputSample, respSample, samples])

  // ---- linking lines between a source row and the targets that use it ----
  const box = useRef<HTMLDivElement>(null)
  const [lines, setLines] = useState<{ x1: number; y1: number; x2: number; y2: number; on: boolean }[]>([])
  useLayoutEffect(() => {
    const el = box.current; if (!el) return
    const bySpecificity = [...sources].sort((a, c) => c.ref.length - a.ref.length)
    const draw = () => {
      const b = el.getBoundingClientRect(), out: typeof lines = []
      for (const r of rows) {
        if (typeof r.value !== 'string') continue
        const t = el.querySelector(`[data-target="${CSS.escape(r.key)}"]`); if (!t) continue
        // the most specific source the expression mentions
        const s = bySpecificity.find(s => mentions(r.value, s.ref))
        if (!s) continue
        const se = el.querySelector(`[data-source="${CSS.escape(s.ref)}"]`); if (!se) continue
        const sr = se.getBoundingClientRect(), tr = t.getBoundingClientRect()
        out.push({ x1: sr.right - b.left, y1: sr.top + sr.height / 2 - b.top, x2: tr.left - b.left, y2: tr.top + tr.height / 2 - b.top, on: picked === s.ref })
      }
      setLines(out)
    }
    draw()
    const ro = new ResizeObserver(draw); ro.observe(el)
    const panes = el.querySelectorAll('.mp-scroll'); panes.forEach(p => p.addEventListener('scroll', draw))
    return () => { ro.disconnect(); panes.forEach(p => p.removeEventListener('scroll', draw)) }
  }, [rows, sources, picked, max])

  const mapResult = isMap && tab === 'request' ? unflatten(reqRows.filter(r => preview[r.key] && 'value' in preview[r.key]).map(r => ({ key: r.key, value: preview[r.key].value }))) : null
  const otherTasks = Object.keys(samples).filter(k => k !== node.id)

  return (
    <div className={'win mapper' + cls} style={{ left: pos.x, top: pos.y }} onKeyDown={e => { if (e.key === 'Escape' && picked) { e.stopPropagation(); setPicked(null) } }}>
      <WinHead title={`Map data: ${node.label || node.id}`} sub={node.type} max={max} onMax={toggle} start={start} onClose={onClose} />
      <div className="wb">
        <div className="tabs">
          <button className={tab === 'request' ? 'on' : ''} onClick={() => { setTab('request'); setPicked(null) }}>{isMap ? 'Input → new body' : 'Input → task settings'}</button>
          <button className={tab === 'response' ? 'on' : ''} onClick={() => { setTab('response'); setPicked(null) }}>Output → properties</button>
          <span className="grow" />
          {tab === 'request' && <label className="mp-src">Sample
            <select value={srcKey} onChange={e => setSrcKey(e.target.value)}>
              <option value="input">input of this task (last run){samples[node.id]?.input === undefined ? ' – none yet' : ''}</option>
              {otherTasks.map(k => <option key={k} value={`task:${k}`}>output of {tasks.find(t => t.id === k)?.label ?? k} (last run)</option>)}
              <option value="paste">pasted JSON</option></select></label>}
        </div>
        {tab === 'request' && srcKey === 'paste' && <label className="fld">Sample input body (JSON){pastedValue === undefined && <span className="error"> not valid JSON</span>}
          <textarea rows={4} spellCheck={false} value={pasted} onChange={e => setPasted(e.target.value)} /></label>}
        {tab === 'response' && <details className="mp-paste" open={respSample === undefined}><summary className="muted">{respSample === undefined ? 'No output sample yet: run the workflow once, add mock data, or paste one' : 'Use another output sample'}</summary>
          <textarea rows={4} spellCheck={false} placeholder='{"id": 7, "status": "ok"}' value={respPasted} onChange={e => setRespPasted(e.target.value)} /></details>}
        <p className="muted mp-help">Drag a field onto a target, or click a field and then a target. {tab === 'request' ? 'Each target keeps an expression you can edit; type ${ for suggestions.' : 'Properties are available to later tasks as ${prop.name}.'}</p>

        <div className="mp" ref={box}>
          <div className="mp-col mp-scroll" aria-label="Source fields">
            {sources.length <= (tab === 'request' ? 1 : 0) && <p className="empty">{tab === 'request' ? 'No sample data. Pick another sample or paste JSON.' : 'No output sample.'}</p>}
            {sources.map(s => <div key={s.ref} data-source={s.ref} draggable tabIndex={0} role="button" aria-pressed={picked === s.ref}
              className={'mp-src-row' + (picked === s.ref ? ' on' : '')} style={{ paddingLeft: 8 + Math.max(0, s.depth) * 12 }}
              onDragStart={e => { e.dataTransfer.setData('text/x-aintegra-ref', s.ref); e.dataTransfer.effectAllowed = 'link' }}
              onClick={() => setPicked(picked === s.ref ? null : s.ref)} onKeyDown={e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); setPicked(picked === s.ref ? null : s.ref) } }}>
              <span className="mp-name">{s.depth < 0 ? <i>{s.label}</i> : s.label.split(/[.]/).pop()}</span><span className={'mp-type t-' + s.type}>{s.type}</span>
              {s.type !== 'object' && s.type !== 'array' && <span className="mp-sample">{short(s.sample)}</span>}</div>)}
          </div>
          <svg className="mp-lines" aria-hidden="true">{lines.map((l, i) => {
            const mx = (l.x1 + l.x2) / 2
            return <path key={i} d={`M${l.x1},${l.y1} C${mx},${l.y1} ${mx},${l.y2} ${l.x2},${l.y2}`} className={l.on ? 'on' : ''} />
          })}</svg>
          <div className="mp-col mp-scroll mp-targets" aria-label="Targets">
            {rows.map(r => <TargetRow key={r.key} name={r.key} value={r.value} response={tab === 'response'} picked={picked} preview={preview[r.key]}
              onLink={ref => link(r.key, ref)} onChange={v => setRow(r.key, v)} />)}
            <div className="mp-add"><input placeholder={tab === 'response' ? 'new property name' : isMap ? 'new field, e.g. customer.name' : 'another setting, e.g. headers.X-Id'} value={newKey}
              onChange={e => setNewKey(e.target.value)} onKeyDown={e => { if (e.key === 'Enter') addTarget() }} />
              <button disabled={!newKey.trim()} onClick={addTarget}>Add{picked ? ' and link' : ''}</button></div>
          </div>
        </div>
        {mapResult && Object.keys(mapResult).length > 0 && <><h4>New body with the sample</h4><pre>{JSON.stringify(mapResult, null, 2)}</pre></>}
      </div>
    </div>
  )
}

/** Whether an expression uses a source: `${body.a}`, `${body.a | 'x'}` and `{{ Number(body.a) }}` all use `body.a`. */
function mentions(expr: string, ref: string) {
  const inner = ref.startsWith('${') ? ref.slice(2, -1) : ref
  return new RegExp(inner.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '(?![\\w.[])').test(expr)
}

function pathValue(root: Json, p: string): Json {
  const s = p.trim().replace(/^\$\.?/, '')
  let cur = root
  for (const seg of s.split('.').filter(Boolean)) {
    const m = /^([^[]*)((\[\d+\])*)$/.exec(seg); if (!m) return undefined
    if (m[1]) cur = cur?.[m[1]]
    for (const ix of m[2].match(/\d+/g) ?? []) cur = cur?.[+ix]
  }
  return cur
}

function TargetRow({ name, value, response, picked, preview, onLink, onChange }: {
  name: string; value: Json; response: boolean; picked: string | null; preview?: { value?: Json; error?: string }; onLink: (ref: string) => void; onChange: (v: Json) => void
}) {
  const [over, setOver] = useState(false)
  const text = toText(value)
  const js = jsPath(text)
  const hasDefault = /\|\s*('[^']*'|"[^"]*"|-?\d)/.test(text)
  const withDefault = () => {
    const d = prompt('Value to use when the field is missing or empty:'); if (d === null) return
    const lit = /^-?\d+(\.\d+)?$|^(true|false)$/.test(d) ? d : `'${d.replace(/'/g, '')}'`
    onChange(text.replace(/\}\s*$/, ` | ${lit}}`))
  }
  return (
    <div data-target={name} className={'mp-tgt' + (over ? ' over' : '') + (picked ? ' armed' : '')}
      onDragOver={e => { if (e.dataTransfer.types.includes('text/x-aintegra-ref')) { e.preventDefault(); setOver(true) } }} onDragLeave={() => setOver(false)}
      onDrop={e => { e.preventDefault(); setOver(false); const r = e.dataTransfer.getData('text/x-aintegra-ref'); if (r) onLink(r) }}
      onClick={e => { if (picked && !(e.target as HTMLElement).closest('input, button, textarea')) onLink(picked) }}>
      <div className="mp-tname"><b>{name}</b>
        {picked && <button className="mp-linkbtn" onClick={() => onLink(picked)}>Link here</button>}
        {!response && text && <span className="mp-acts">
          {/^\$\{[^}]*\}$/.test(text.trim()) && !hasDefault && <button onClick={withDefault} title="Use a value when the field is missing">Default…</button>}
          {js && <button onClick={() => onChange(`{{ Number(${js}) }}`)} title="Convert to a number">123</button>}
          {js && <button onClick={() => onChange(`{{ String(${js}) }}`)} title="Convert to text">abc</button>}
          {js && <button onClick={() => onChange(`{{ Boolean(${js}) }}`)} title="Convert to true/false">bool</button>}
        </span>}
        {text && <button className="x" title="Remove the link" onClick={() => onChange(undefined)}>×</button>}</div>
      {response
        ? <input value={text} spellCheck={false} placeholder="$.body.field" onChange={e => onChange(e.target.value)} />
        : <RefText value={text} placeholder="${body.field}, a constant, or {{ js }}" onChange={v => onChange(fromText(v))} />}
      {preview && (preview.error ? <span className="mp-prev error">{preview.error}</span> : <span className="mp-prev" title="Value with the sample data">= {short(preview.value) || <i>missing</i>}</span>)}
    </div>
  )
}
