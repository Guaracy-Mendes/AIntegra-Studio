import { go } from '../App'
import { useEffect, useMemo, useRef, useState } from 'react'
import { api, sse, type ExecEvent, type ExecSummary, type TaskRun } from '../api'

export function Executions({ id }: { id?: string }) {
  const [items, setItems] = useState<ExecSummary[]>([])
  const [status, setStatus] = useState('')
  const [q, setQ] = useState('')
  const [total, setTotal] = useState(0)
  const [limit, setLimit] = useState(50)
  const qs = () => { const p = new URLSearchParams({ limit: String(limit) }); if (status) p.set('status', status); if (q.trim()) p.set('q', q.trim()); return p }
  const load = () => api.get('/v1/executions?' + qs()).then(r => { setItems(r.items); setTotal(r.total ?? r.items.length) })
  useEffect(() => { const t = window.setTimeout(load, q ? 250 : 0); return () => clearTimeout(t) }, [status, q, limit])
  useEffect(() => { // live list: any execution status change triggers a refresh
    const es = sse('/v1/executions/stream')
    let t: number | undefined
    es.addEventListener('execution', () => { clearTimeout(t); t = window.setTimeout(load, 150) })
    return () => es.close()
  }, [status, q, limit])
  return (
    <div className="split">
      <section className="list">
        <div className="row"><h1>Executions</h1><span className="grow" />
          <select value={status} onChange={e => { setStatus(e.target.value); setLimit(50) }}><option value="">all</option><option>running</option><option>succeeded</option><option>failed</option><option>cancelled</option></select></div>
        <input className="search" placeholder="Search workflow, id, correlation id or trigger…" value={q} onChange={e => { setQ(e.target.value); setLimit(50) }} />
        {items.length === 0 && <p className="empty">{q || status ? 'No execution matches this filter.' : 'No executions yet. Run a workflow from the designer.'}</p>}
        {items.map(e => (
          <a key={e.id} href={`#/executions/${e.id}`} className={'xrow' + (e.id === id ? ' on' : '')}>
            <span className={'badge ' + e.status}>{e.status}</span><b>{e.workflow_name || e.workflow_id}</b>
            <span className="muted">{e.trigger}{e.uses_mocks ? ' · mock' : ''} · {e.duration_ms != null ? e.duration_ms + ' ms' : '…'}</span>
            <span className="muted">{new Date(e.started_at).toLocaleTimeString()}</span></a>))}
        {items.length < total && <button className="more" onClick={() => setLimit(l => l + 50)}>Show more ({total - items.length} left)</button>}
      </section>
      <section className="detail">{id ? <Detail key={id} id={id} /> : <p className="empty">Select an execution to see its tasks and logs.</p>}</section>
    </div>
  )
}

function Detail({ id }: { id: string }) {
  const [ex, setEx] = useState<ExecSummary | null>(null)
  const [tasks, setTasks] = useState<TaskRun[]>([])
  const [events, setEvents] = useState<ExecEvent[]>([])
  const [sel, setSel] = useState<string | null>(null)
  const [at, setAt] = useState<number | null>(null) // playback position in ms; null = live/all
  const [playing, setPlaying] = useState(false)
  const logRef = useRef<HTMLDivElement>(null)
  const refresh = () => Promise.all([api.get('/v1/executions/' + id), api.get(`/v1/executions/${id}/tasks`)]).then(([e, t]) => { setEx(e); setTasks(t.items) })
  useEffect(() => {
    refresh()
    const es = sse(`/v1/executions/${id}/stream`)
    let t: number | undefined
    es.addEventListener('exec', (m: MessageEvent) => {
      const ev: ExecEvent = JSON.parse(m.data)
      setEvents(p => p.some(x => x.seq === ev.seq) ? p : [...p, ev])
      clearTimeout(t); t = window.setTimeout(refresh, 100)
      if (ev.kind === 'execution.finished') es.close()
    })
    return () => es.close()
  }, [id])
  useEffect(() => { logRef.current?.scrollTo(0, logRef.current.scrollHeight) }, [events.length])

  const ordered = useMemo(() => {
    const out: { t: TaskRun; depth: number }[] = []
    const walk = (parent: string | null, depth: number) => tasks.filter(t => t.parent_id === parent).forEach(t => { out.push({ t, depth }); walk(t.id, depth + 1) })
    walk(null, 0); return out
  }, [tasks])
  const t0 = events.length ? new Date(events[0].ts).getTime() : 0
  const total = Math.max(1, ex?.duration_ms ?? (events.length ? new Date(events[events.length - 1].ts).getTime() - t0 : 1))
  useEffect(() => {
    if (!playing) return
    const h = window.setInterval(() => setAt(a => { const n = (a ?? 0) + Math.max(1, total / 60); if (n >= total) { setPlaying(false); return total } return n }), 50)
    return () => clearInterval(h)
  }, [playing, total])
  const state = (t: TaskRun) => at == null ? t.status : (t.offset_ms ?? 0) > at ? 'queued' : (t.offset_ms ?? 0) + (t.duration_ms ?? 0) > at ? 'running' : t.status
  const cur = tasks.find(t => t.id === sel)
  const visible = at == null ? events : events.filter(e => new Date(e.ts).getTime() - t0 <= at)
  const shown = sel ? visible.filter(e => e.task_run_id === sel) : visible
  const cancel = () => api.post(`/v1/executions/${id}/cancel`)
  const rerun = async () => { const r = await api.post(`/v1/executions/${id}/rerun`); go('executions/' + r.execution_id) }
  const [actErr, setActErr] = useState('')
  const resume = async () => {
    setActErr('')
    try { const r = await api.post(`/v1/executions/${id}/resume`); go('executions/' + r.execution_id) } catch (e: any) { setActErr(e.message) }
  }
  const origin = (() => { // the execution this one continues or repeats
    for (const p of ['subflow:', 'resume:']) if (ex?.trigger.startsWith(p)) return { kind: p.slice(0, -1), id: ex.trigger.slice(p.length) }
    return null
  })()

  if (!ex) return <p className="muted">Loading…</p>
  return (
    <div>
      <div className="row"><h2>{ex.workflow_name}</h2><span className={'badge ' + ex.status}>{ex.status}</span><span className="muted">v{ex.version} · {ex.env} · {ex.trigger}</span>
        <span className="grow" />{ex.status === 'running' ? <button className="danger" onClick={cancel}>Cancel</button> : <>
          {ex.resumable && <button className="primary" onClick={resume} title={`Continue from task ${ex.resumed_at}, keeping the results of the tasks before it`}>Run again from the failed task</button>}
          <button onClick={rerun}>Run again with the same input</button></>}</div>
      {actErr && <p className="error">{actErr}</p>}
      {ex.error && <ErrorView e={ex.error} />}
      {origin && <p className="muted">{origin.kind === 'subflow' ? 'Called by' : 'Continues'} <a href={`#/executions/${origin.id}`}>execution {origin.id.slice(0, 12)}</a></p>}
      <div className="row play">
        <button onClick={() => { if (at == null || at >= total) setAt(0); setPlaying(p => !p) }}>{playing ? 'Pause' : 'Replay'}</button>
        <input type="range" min={0} max={total} step={1} value={at ?? total} onChange={e => { setPlaying(false); setAt(+e.target.value) }} />
        <span className="muted">{Math.round(at ?? total)} / {total} ms</span>
        {at != null && <button onClick={() => { setPlaying(false); setAt(null) }}>Show all</button>}
      </div>
      <div className="cols">
        <div>
          <h3>Tasks</h3>
          <table className="tasks"><tbody>
            {ordered.map(({ t, depth }) => (
              <tr key={t.id} className={t.id === sel ? 'on' : ''} onClick={() => setSel(t.id === sel ? null : t.id)}>
                <td style={{ paddingLeft: 8 + depth * 16 }}><span className={'dot ' + state(t)} />{t.label}{t.iteration != null && <span className="muted"> #{t.iteration + 1}</span>}{t.is_mock && <span className="chip">mock</span>}</td>
                <td className="muted">{t.agent_type}</td><td className="muted">{t.attempt > 1 ? `${t.attempt} tries · ` : ''}{t.duration_ms ?? '…'} ms</td></tr>))}
          </tbody></table>
          {cur && <div className="io"><h3>{cur.label}</h3>
            {cur.error && <ErrorView e={cur.error} />}
            {cur.output?.execution_id && cur.agent_type === 'flow.subflow' && <p><a href={`#/executions/${cur.output.execution_id}`}>Open the called execution</a></p>}
            <h4>Input</h4><pre>{JSON.stringify(cur.input, null, 2)}</pre><h4>Output</h4><pre>{JSON.stringify(cur.output, null, 2)}</pre></div>}
        </div>
        <div>
          <h3>Log {sel ? <span className="muted">(selected task)</span> : null}</h3>
          <div className="log" ref={logRef}>
            {shown.filter(e => e.kind !== 'task.output' || !sel).map(e => (
              <div key={e.seq} className={'ln ' + e.level}><span className="muted">{new Date(e.ts).toLocaleTimeString()}</span> <b>{e.task_id ?? 'execution'}</b> <i>{e.kind}</i> {summ(e)}</div>))}
          </div>
        </div>
      </div>
    </div>
  )
}

/** An error with its cause chain and, for a failed sub-workflow, a link to the execution that failed. */
function ErrorView({ e }: { e: any }) {
  const child = e.details?.child_execution_id
  return <div className="error">{e.code}: {e.message}
    {e.cause?.length > 0 && <ul className="cause">{e.cause.map((c: any, i: number) => <li key={i}>caused by {c.code}: {c.message}</li>)}</ul>}
    {child && <div><a href={`#/executions/${child}`}>Open the failed sub-workflow execution</a></div>}</div>
}

function summ(e: ExecEvent) {
  const d = e.data ?? {}
  if (e.kind === 'task.log') return d.message
  if (e.kind === 'task.error') return `${d.code}: ${d.message}`
  if (e.kind === 'task.finished') return `${d.status} in ${d.duration_ms} ms`
  if (e.kind === 'task.retry') return `attempt ${d.attempt} after ${d.wait_ms} ms`
  if (e.kind === 'execution.finished') return `${d.status} in ${d.duration_ms} ms`
  return ''
}
