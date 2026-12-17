import { useEffect, useState } from 'react'
import { api } from '../api'
import { go } from '../App'

export function Workflows() {
  const [items, setItems] = useState<any[]>([])
  const [name, setName] = useState('')
  const [err, setErr] = useState('')
  const load = () => api.get('/v1/workflows').then(r => setItems(r.items)).catch(e => setErr(e.message))
  useEffect(() => { load() }, [])
  const create = async () => {
    if (!name.trim()) return
    try {
      const r = await api.post('/v1/workflows', { name, mode: 'sync', nodes: [{ id: 'trigger', type: 'trigger.manual', label: 'Start', x: 80, y: 120 }], edges: [] })
      go('designer/' + r.summary.id)
    } catch (e: any) { setErr(e.message) }
  }
  const exportWf = async (w: any) => {
    const r = await api.get('/v1/workflows/' + w.id)
    const a = document.createElement('a')
    a.href = URL.createObjectURL(new Blob([JSON.stringify(r.draft, null, 2)], { type: 'application/json' }))
    a.download = w.name.replace(/[^\w.-]+/g, '-').toLowerCase() + '.workflow.json'
    a.click(); URL.revokeObjectURL(a.href)
  }
  const importWf = async (file?: File) => {
    if (!file) return
    setErr('')
    try {
      const doc = JSON.parse(await file.text())
      if (!Array.isArray(doc.nodes)) throw new Error('This file is not a workflow: it has no "nodes" list.')
      delete doc.id
      const r = await api.post('/v1/workflows', doc)
      go('designer/' + r.summary.id)
    } catch (e: any) { setErr('Import failed: ' + e.message) }
  }
  return (
    <section className="page">
      <h1>Workflows</h1>
      <p className="muted">Design, version and deploy integrations. Every task is an agent that reads and writes JSON.</p>
      <div className="row"><input placeholder="New workflow name" value={name} onChange={e => setName(e.target.value)} onKeyDown={e => e.key === 'Enter' && create()} />
        <button className="primary" onClick={create}>New workflow</button>
        <label className="btn">Import…<input type="file" accept=".json,application/json" hidden onChange={e => { importWf(e.target.files?.[0]); e.target.value = '' }} /></label></div>
      {err && <p className="error">{err}</p>}
      {items.length === 0 ? <p className="empty">No workflows yet. Name one above to start designing.</p> : (
        <table><thead><tr><th>Name</th><th>Mode</th><th>Nodes</th><th>Latest version</th><th>Edited</th><th /></tr></thead>
          <tbody>{items.map(w => (
            <tr key={w.id}><td><a href={`#/designer/${w.id}`}>{w.name}</a></td><td>{w.mode}</td><td>{w.nodes}</td>
              <td>{w.latest_version ? <span className="chip">v{w.latest_version}</span> : <span className="muted">draft only</span>}</td>
              <td>{new Date(w.updated_at).toLocaleString()}</td>
              <td className="acts"><button onClick={() => exportWf(w)}>Export</button><button onClick={async () => { if (confirm(`Delete "${w.name}"?`)) { await api.del('/v1/workflows/' + w.id); load() } }}>Delete</button></td></tr>))}</tbody></table>)}
    </section>
  )
}
