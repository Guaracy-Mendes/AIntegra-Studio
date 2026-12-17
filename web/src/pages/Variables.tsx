import { useEffect, useState } from 'react'
import { api } from '../api'

export function Variables() {
  const [items, setItems] = useState<any[]>([])
  const [wfs, setWfs] = useState<any[]>([])
  const [f, setF] = useState({ name: '', scope: 'global', secure: false, value: '' })
  const [err, setErr] = useState('')
  const [revealed, setRevealed] = useState<Record<string, string>>({})
  const load = () => Promise.all([api.get('/v1/variables'), api.get('/v1/workflows')]).then(([v, w]) => { setItems(v.items); setWfs(w.items) })
  useEffect(() => { load() }, [])
  const add = async () => {
    setErr('')
    let value: any = f.value
    if (!f.secure) { try { value = JSON.parse(f.value) } catch { /* plain string */ } }
    try { await api.post('/v1/variables', { id: '', name: f.name, scope: f.scope, secure: f.secure, value }); setF({ ...f, name: '', value: '' }); load() } catch (e: any) { setErr(e.message) }
  }
  const exportVars = async () => {
    const r = await api.get('/v1/variables-export')
    const a = document.createElement('a')
    a.href = URL.createObjectURL(new Blob([JSON.stringify(r, null, 2)], { type: 'application/json' })); a.download = 'variables.json'; a.click(); URL.revokeObjectURL(a.href)
  }
  const importVars = async (file?: File) => {
    if (!file) return
    setErr('')
    try {
      const r = await api.post('/v1/variables-import', JSON.parse(await file.text()))
      setErr(`Imported: ${r.created} new, ${r.updated} updated` + (r.skipped.length ? `, ${r.skipped.length} skipped (${r.skipped.map((x: any) => x.name ?? 'entry').join(', ')}: enter secure values by hand).` : '.'))
      load()
    } catch (e: any) { setErr('Import failed: ' + e.message) }
  }
  const scopeName = (s: string) => s === 'global' ? 'Global' : s.startsWith('env:') ? 'Environment: ' + s.slice(4) : wfs.find(w => w.id === s)?.name ?? s
  return (
    <section className="page">
      <h1>Variables</h1>
      <p className="muted">Global, per-environment and workflow-local values. An environment value overrides the global one of the same name when a deployment runs in that environment. Reference them as <code>{'${global.name}'}</code>, <code>{'${var.name}'}</code> or <code>{'${secret.name}'}</code>. Secure values are masked everywhere and encrypted at rest.</p>
      <div className="card form">
        <input placeholder="name" value={f.name} onChange={e => setF({ ...f, name: e.target.value })} />
        <select value={f.scope} onChange={e => setF({ ...f, scope: e.target.value })}><option value="global">Global</option><option value="env:dev">Environment: dev</option><option value="env:test">Environment: test</option><option value="env:prod">Environment: prod</option>{wfs.map(w => <option key={w.id} value={w.id}>{w.name}</option>)}</select>
        <input placeholder={f.secure ? 'secret value' : 'value (text or JSON)'} type={f.secure ? 'password' : 'text'} value={f.value} onChange={e => setF({ ...f, value: e.target.value })} />
        <label className="chk"><input type="checkbox" checked={f.secure} onChange={e => setF({ ...f, secure: e.target.checked })} /> Secure</label>
        <button className="primary" onClick={add} disabled={!f.name.trim()}>Add variable</button>
        <button onClick={exportVars}>Export</button>
        <label className="btn">Import…<input type="file" accept=".json,application/json" hidden onChange={e => { importVars(e.target.files?.[0]); e.target.value = '' }} /></label>
      </div>
      {err && <p className="error">{err}</p>}
      {items.length === 0 ? <p className="empty">No variables yet.</p> : (
        <table><thead><tr><th>Name</th><th>Scope</th><th>Value</th><th /></tr></thead>
          <tbody>{items.map(v => (
            <tr key={v.id}><td><code>{v.name}</code>{v.secure && <span className="chip">secure</span>}</td><td>{scopeName(v.scope)}</td>
              <td><code>{revealed[v.id] ?? (typeof v.value === 'string' ? v.value : JSON.stringify(v.value))}</code></td>
              <td className="acts">{v.secure && (revealed[v.id] === undefined
                ? <button onClick={async () => { const r = await api.post(`/v1/variables/${v.id}/reveal`); setRevealed({ ...revealed, [v.id]: String(r.value) }) }}>Reveal</button>
                : <button onClick={() => { const { [v.id]: _, ...rest } = revealed; setRevealed(rest) }}>Hide</button>)}
                <button className="danger" onClick={async () => { if (confirm(`Delete ${v.name}?`)) { await api.del('/v1/variables/' + v.id); load() } }}>Delete</button></td></tr>))}</tbody></table>)}
      <p className="muted">Revealing a secure value is recorded in the audit log.</p>
    </section>
  )
}
