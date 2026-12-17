import { useEffect, useState } from 'react'
import { api } from '../api'

export function Catalog() {
  const [items, setItems] = useState<any[]>([])
  const [open, setOpen] = useState<any>(null)
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null)
  const [mock, setMock] = useState<any>(null)
  const load = () => api.get('/v1/catalogs').then(r => setItems(r.items))
  useEffect(() => { load() }, [])
  const upload = async (f: File) => {
    try {
      const r = await api.post('/v1/catalogs', { spec: await f.text() })
      const br = r.diff?.breaking?.length
      setMsg({ ok: !br, text: r.unchanged ? `No changes (still v${r.version})` : `Imported ${r.id} v${r.version}` + (br ? ` — ${br} breaking change(s): ${r.diff.breaking.slice(0, 3).join('; ')}` : '') }); load()
    } catch (e: any) { setMsg({ ok: false, text: e.message }) }
  }
  const show = async (id: string) => { setMock(null); setOpen((await api.get('/v1/catalogs/' + id))) }
  return (
    <section className="page">
      <h1>API catalog</h1>
      <p className="muted">Upload an OpenAPI 3 file (JSON or YAML). Each change creates a new immutable version, with a breaking-change check.</p>
      <div className="row"><label className="filebtn">Upload OpenAPI file<input type="file" accept=".json,.yaml,.yml" onChange={e => e.target.files?.[0] && upload(e.target.files[0])} /></label></div>
      {msg && <p className={msg.ok ? 'ok' : 'error'}>{msg.text}</p>}
      {items.length === 0 ? <p className="empty">No APIs yet. Upload a spec to call its operations from a workflow with the Catalog API call agent.</p> : (
        <table><thead><tr><th>API</th><th>Spec version</th><th>Catalog version</th><th>Operations</th></tr></thead>
          <tbody>{items.map(c => <tr key={c.id} onClick={() => show(c.id)} className="click"><td><a>{c.title}</a> <span className="muted">{c.id}</span></td><td>{c.api_version}</td><td><span className="chip">v{c.latest_version}</span></td><td>{c.operations}</td></tr>)}</tbody></table>)}
      {open && <div className="card"><h3>{open.catalog.title} <span className="muted">v{open.version}</span></h3>
        <table><tbody>{open.catalog.operations.map((o: any) => (
          <tr key={o.id}><td><span className={'m ' + o.method}>{o.method}</span></td><td><code>{o.path}</code></td><td>{o.id}</td><td className="muted">{o.summary}</td>
            <td><button onClick={async () => setMock({ op: o.id, ...(await api.get(`/v1/catalogs/${open.id}/operations/${o.id}/mock`)) })}>Mock data</button></td></tr>))}</tbody></table>
        {mock && <div><h4>Example for {mock.op}</h4><pre>{JSON.stringify({ request: mock.request, response: mock.response }, null, 2)}</pre></div>}</div>}
    </section>
  )
}
