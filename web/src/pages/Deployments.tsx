import { useEffect, useState } from 'react'
import { api } from '../api'

export function Deployments() {
  const [deps, setDeps] = useState<any[]>([])
  const [wfs, setWfs] = useState<any[]>([])
  const [f, setF] = useState({ wf: '', version: '', env: 'dev' })
  const [versions, setVersions] = useState<any[]>([])
  const [bundle, setBundle] = useState<any>(null)
  const [diff, setDiff] = useState<any>(null)
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null)
  const load = () => Promise.all([api.get('/v1/deployments'), api.get('/v1/workflows')]).then(([d, w]) => { setDeps(d.items); setWfs(w.items) })
  useEffect(() => { load() }, [])
  useEffect(() => { setDiff(null); if (f.wf) api.get(`/v1/workflows/${f.wf}/versions`).then(r => { setVersions(r.items); setF(x => ({ ...x, version: String(r.items.at(-1)?.version ?? '') })) }) }, [f.wf])
  const name = (id: string) => wfs.find(w => w.id === id)?.name ?? id
  const deploy = async () => {
    try { const d = await api.post(`/v1/workflows/${f.wf}/deploy`, { version: +f.version, env: f.env }); setMsg({ ok: true, text: `Deployed v${d.version} to ${d.env}` }); load() } catch (e: any) { setMsg({ ok: false, text: e.message }) }
  }
  const undeploy = async (d: any) => {
    if (!confirm(`Stop ${name(d.workflow_id)} v${d.version} in ${d.env}? Its triggers stop receiving work.`)) return
    try { await api.post(`/v1/deployments/${d.id}/undeploy`); setMsg({ ok: true, text: `Undeployed ${name(d.workflow_id)} from ${d.env}` }); load() } catch (e: any) { setMsg({ ok: false, text: e.message }) }
  }
  // the version that ran in this environment before the given deployment
  const previous = (d: any) => deps.filter(x => x.workflow_id === d.workflow_id && x.env === d.env && x.version !== d.version && x.deployed_at < d.deployed_at)
    .sort((a, b) => b.deployed_at.localeCompare(a.deployed_at))[0]?.version ?? (d.version > 1 ? d.version - 1 : null)
  const rollback = async (d: any, v: number) => {
    if (!confirm(`Roll ${name(d.workflow_id)} in ${d.env} back from v${d.version} to v${v}?`)) return
    try { await api.post(`/v1/workflows/${d.workflow_id}/deploy`, { version: v, env: d.env }); setMsg({ ok: true, text: `Rolled back to v${v} in ${d.env}` }); load() } catch (e: any) { setMsg({ ok: false, text: e.message }) }
  }
  const compare = async () => {
    const n = +f.version; if (n < 2) return setDiff({ none: true })
    setDiff(await api.get(`/v1/workflows/${f.wf}/diff?from=${n - 1}&to=${n}`))
  }
  return (
    <section className="page">
      <h1>Deployments</h1>
      <p className="muted">Deploy an immutable workflow version to an environment. Each deployment produces a Camel route bundle.</p>
      <div className="card form">
        <select value={f.wf} onChange={e => setF({ ...f, wf: e.target.value })}><option value="">Choose workflow…</option>{wfs.map(w => <option key={w.id} value={w.id}>{w.name}</option>)}</select>
        <select value={f.version} onChange={e => setF({ ...f, version: e.target.value })} disabled={!versions.length}>{versions.map(v => <option key={v.version} value={v.version}>v{v.version}{v.note ? ` — ${v.note}` : ''}</option>)}</select>
        <select value={f.env} onChange={e => setF({ ...f, env: e.target.value })}><option>dev</option><option>test</option><option>prod</option></select>
        <button onClick={compare} disabled={!f.version}>What changed?</button>
        <button className="primary" onClick={deploy} disabled={!f.wf || !f.version}>Deploy</button>
      </div>
      {f.wf && versions.length === 0 && <p className="empty">This workflow has no published version. Publish it from the designer first.</p>}
      {msg && <p className={msg.ok ? 'ok' : 'error'}>{msg.text}</p>}
      {diff && (diff.none ? <p className="muted">This is the first version.</p> : <div className="card"><b>Changes from v{+f.version - 1}</b>
        <p>Added: {diff.nodes.added.join(', ') || '—'} · Removed: {diff.nodes.removed.join(', ') || '—'} · Changed: {diff.nodes.changed.join(', ') || '—'}</p>
        <p className="muted">{diff.edges.added.length} connection(s) added, {diff.edges.removed.length} removed{diff.properties_changed ? ' · workflow properties changed' : ''}</p></div>)}
      {deps.length === 0 ? <p className="empty">Nothing deployed yet.</p> : (
        <table><thead><tr><th>Workflow</th><th>Version</th><th>Environment</th><th>Status</th><th>Deployed</th><th /></tr></thead>
          <tbody>{deps.map(d => (
            <tr key={d.id}><td>{name(d.workflow_id)}</td><td><span className="chip">v{d.version}</span></td><td>{d.env}</td>
              <td><span className={'badge ' + (d.status === 'active' ? 'succeeded' : '')}>{d.status}</span></td><td>{new Date(d.deployed_at).toLocaleString()}</td>
              <td className="actions"><button onClick={async () => setBundle(await api.get(`/v1/deployments/${d.id}/bundle`))}>Camel bundle</button>
                {d.status === 'active' && previous(d) != null && <button onClick={() => rollback(d, previous(d))}>Roll back to v{previous(d)}</button>}
                {d.status === 'active' && <button className="danger" onClick={() => undeploy(d)}>Undeploy</button>}</td></tr>))}</tbody></table>)}
      {bundle && <div className="card"><div className="row"><b>Camel bundle</b><span className="muted">{bundle.hash}</span><span className="grow" /><button onClick={() => setBundle(null)}>Close</button></div>
        {bundle.files.map((f: any) => <div key={f.path}><h4>{f.path}</h4><pre>{f.content}</pre></div>)}</div>}
    </section>
  )
}
