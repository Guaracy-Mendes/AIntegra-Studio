import { useEffect, useState } from 'react'
import { api, type Connection, type Json } from '../api'

const MASK = '••••••'

/** One field of a connection template: `secret` fields are encrypted at rest and reach tasks as `${secret.…}`. */
interface Field { key: string; hint?: string; secret?: boolean }
interface Template { kind: string; label: string; agents: string[]; fields: Field[] }

/** Per-kind templates: the keys match the settings the connector agents read, so a task only names the connection. */
export const TEMPLATES: Template[] = [
  { kind: 'postgres', label: 'PostgreSQL', agents: ['db.postgres', 'pgvector', 'trigger.db'], fields: [{ key: 'url', secret: true, hint: 'postgres://user:password@host:5432/db' }] },
  { kind: 'mysql', label: 'MySQL / MariaDB', agents: ['db.mysql'], fields: [{ key: 'url', secret: true, hint: 'mysql://user:password@host:3306/db' }] },
  { kind: 'jdbc', label: 'JDBC (SQL Server, Oracle…)', agents: ['db.jdbc'], fields: [{ key: 'url', secret: true, hint: 'jdbc:sqlserver://host:1433;databaseName=db;user=…;password=…' }] },
  { kind: 'mongodb', label: 'MongoDB', agents: ['mongo'], fields: [{ key: 'url', secret: true, hint: 'mongodb://user:password@host:27017' }, { key: 'database', hint: 'app' }] },
  { kind: 'redis', label: 'Redis', agents: ['redis'], fields: [{ key: 'url', secret: true, hint: 'redis://:password@host:6379/0' }] },
  { kind: 'rabbitmq', label: 'RabbitMQ', agents: ['rabbit.publish', 'rabbit.get', 'trigger.rabbit'], fields: [{ key: 'url', secret: true, hint: 'amqp://user:password@host:5672/%2f' }] },
  { kind: 'kafka', label: 'Kafka', agents: ['kafka.produce', 'kafka.consume', 'trigger.kafka'], fields: [{ key: 'brokers', hint: 'broker1:9092,broker2:9092' }, { key: 'sasl_mechanism', hint: 'PLAIN / SCRAM-SHA-256 (optional)' },
    { key: 'sasl_username' }, { key: 'sasl_password', secret: true }, { key: 'tls', hint: 'true / false' }, { key: 'ca_cert', hint: 'PEM (optional)' }] },
  { kind: 'http', label: 'HTTP / REST API', agents: ['http.request', 'webhook.out', 'api.http', 'graphql', 'soap', 'grpc', 'api.catalog'], fields: [{ key: 'base_url', hint: 'https://api.example.com (task URLs starting with / are joined to it)' },
    { key: 'headers.Authorization', secret: true, hint: 'Bearer …' }] },
  { kind: 'sftp', label: 'SFTP / FTP', agents: ['ftp', 'trigger.file'], fields: [{ key: 'protocol', hint: 'sftp, ftp or ftps' }, { key: 'host' }, { key: 'port', hint: '22' }, { key: 'username' },
    { key: 'password', secret: true }, { key: 'private_key', secret: true, hint: 'PEM (instead of a password)' }, { key: 'host_key', hint: 'SHA256:… fingerprint (recommended)' }] },
  { kind: 'smtp', label: 'SMTP (email)', agents: ['email.send'], fields: [{ key: 'host' }, { key: 'port', hint: '587' }, { key: 'tls', hint: 'starttls, implicit or none' }, { key: 'username' }, { key: 'password', secret: true }, { key: 'from', hint: 'noreply@example.com' }] },
  { kind: 'ldap', label: 'LDAP / Active Directory', agents: ['ldap'], fields: [{ key: 'url', hint: 'ldap://host:389' }, { key: 'bind_dn', hint: 'cn=admin,dc=example,dc=org' }, { key: 'password', secret: true }] },
  { kind: 'jms', label: 'ActiveMQ / JMS (STOMP)', agents: ['jms'], fields: [{ key: 'host' }, { key: 'port', hint: '61613' }, { key: 'username' }, { key: 'password', secret: true }] },
  { kind: 'smpp', label: 'SMPP (SMS)', agents: ['smpp'], fields: [{ key: 'host' }, { key: 'port', hint: '2775' }, { key: 'system_id' }, { key: 'password', secret: true }, { key: 'system_type' }] },
  { kind: 'llm', label: 'LLM endpoint (OpenAI-compatible)', agents: ['ai.llm', 'ai.agent', 'ai.embed', 'ai.rag'], fields: [{ key: 'base_url', hint: 'http://127.0.0.1:11434/v1' }, { key: 'model', hint: 'llama3.1' }, { key: 'api_key', secret: true }] },
  { kind: 'aws', label: 'AWS / S3-compatible', agents: ['aws'], fields: [{ key: 'region', hint: 'us-east-1' }, { key: 'endpoint', hint: 'http://127.0.0.1:9000 for MinIO (optional)' }, { key: 'access_key' }, { key: 'secret_key', secret: true }, { key: 'session_token', secret: true }] },
  { kind: 'generic', label: 'Generic (any settings)', agents: [], fields: [] },
]
export const template = (kind: string) => TEMPLATES.find(t => t.kind === kind) ?? TEMPLATES[TEMPLATES.length - 1]
/** The connection kinds that fit an agent type (all kinds when none is specific to it). */
export const kindsFor = (agent: string) => TEMPLATES.filter(t => t.agents.includes(agent)).map(t => t.kind)

const getPath = (o: Json, p: string) => p.split('.').reduce((x, k) => (x == null ? undefined : x[k]), o)
function setPath(o: Json, p: string, v: Json) {
  const ks = p.split('.'); const root = { ...o }; let cur = root
  for (const k of ks.slice(0, -1)) { cur[k] = typeof cur[k] === 'object' && cur[k] ? { ...cur[k] } : {}; cur = cur[k] }
  if (v === '' || v === undefined) delete cur[ks[ks.length - 1]]; else cur[ks[ks.length - 1]] = v
  return root
}
const coerce = (v: string): Json => /^(true|false)$/.test(v) ? v === 'true' : /^\d+$/.test(v) && v.length < 10 ? +v : v

interface Draft { id?: string; name: string; kind: string; description: string; config: Json; secrets: Record<string, string | null>; extra: string }
const blank = (kind = 'postgres'): Draft => ({ name: '', kind, description: '', config: {}, secrets: {}, extra: '{}' })

export function Connections() {
  const [items, setItems] = useState<Connection[]>([])
  const [edit, setEdit] = useState<Draft | null>(null)
  const [err, setErr] = useState('')
  const [tests, setTests] = useState<Record<string, { ok: boolean; message: string; ms: number } | 'busy'>>({})
  const load = () => api.get('/v1/connections').then(r => setItems(r.items)).catch(e => setErr(e.message))
  useEffect(() => { load() }, [])

  const open = (c?: Connection) => {
    setErr('')
    if (!c) return setEdit(blank())
    const t = template(c.kind)
    const known = new Set(t.fields.filter(f => !f.secret).map(f => f.key.split('.')[0]))
    const extra = Object.fromEntries(Object.entries(c.config ?? {}).filter(([k]) => !known.has(k)))
    setEdit({ id: c.id, name: c.name, kind: c.kind, description: c.description ?? '', config: c.config ?? {}, secrets: { ...c.secrets }, extra: JSON.stringify(extra, null, 2) })
  }
  const save = async () => {
    if (!edit) return
    setErr('')
    let extra: Json
    try { extra = JSON.parse(edit.extra || '{}') } catch (e: any) { return setErr('Other settings are not valid JSON: ' + e.message) }
    const t = template(edit.kind)
    let config: Json = {}
    for (const f of t.fields.filter(f => !f.secret)) { const v = getPath(edit.config, f.key); if (v !== undefined && v !== '') config = setPath(config, f.key, v) }
    config = { ...extra, ...config }
    // unchanged secrets go back as the mask (the server keeps them); emptied ones as null (removed)
    const secrets = Object.fromEntries(Object.entries(edit.secrets).map(([k, v]) => [k, v === '' ? null : v]))
    const body = { name: edit.name.trim(), kind: edit.kind, description: edit.description, config, secrets }
    try {
      if (edit.id) await api.put('/v1/connections/' + edit.id, body); else await api.post('/v1/connections', body)
      setEdit(null); load()
    } catch (e: any) { setErr(e.message) }
  }
  const test = async (c: Connection) => {
    setTests(t => ({ ...t, [c.id]: 'busy' }))
    const r = await api.post(`/v1/connections/${c.id}/test`).catch((e: any) => ({ ok: false, message: e.message, ms: 0 }))
    setTests(t => ({ ...t, [c.id]: r }))
  }
  const remove = async (c: Connection) => {
    if (!confirm(`Delete the connection ${c.name}?`)) return
    try { await api.del('/v1/connections/' + c.id); load() } catch (e: any) { setErr(e.message) }
  }

  return (
    <section className="page">
      <h1>Connections</h1>
      <p className="muted">Named endpoints and credentials that tasks reuse: pick one in a task's settings and its values fill in whatever the task leaves empty.
        Secret settings are encrypted at rest, masked everywhere and resolved only when a task runs.</p>
      <div className="row"><button className="primary" onClick={() => open()}>New connection</button></div>
      {err && !edit && <p className="error">{err}</p>}
      {items.length === 0 ? <p className="empty">No connections yet. Add one so tasks can share a database, broker or API account instead of repeating its settings.</p> : (
        <table><thead><tr><th>Name</th><th>Kind</th><th>Used by</th><th>Updated</th><th /></tr></thead>
          <tbody>{items.map(c => {
            const t = tests[c.id]
            return <tr key={c.id}>
              <td><code>{c.name}</code>{c.description && <div className="muted">{c.description}</div>}</td>
              <td>{template(c.kind).label}</td>
              <td>{(c.used_by ?? []).length === 0 ? <span className="muted">not used</span> : (c.used_by as Json[]).map((w: Json) => <a key={w.id} className="chip" href={`#/designer/${w.id}`}>{w.name}</a>)}</td>
              <td className="muted">{c.updated_at ? new Date(c.updated_at).toLocaleString() : ''}</td>
              <td className="acts">
                {t && t !== 'busy' && <span className={t.ok ? 'ok' : 'error'} title={`${t.ms} ms`}>{t.message}</span>}
                <button disabled={t === 'busy'} onClick={() => test(c)}>{t === 'busy' ? 'Testing…' : 'Test'}</button>
                <button onClick={() => open(c)}>Edit</button>
                <button className="danger" onClick={() => remove(c)}>Delete</button></td></tr>
          })}</tbody></table>)}
      {edit && <ConnectionForm draft={edit} setDraft={setEdit} err={err} onSave={save} onCancel={() => { setEdit(null); setErr('') }} />}
    </section>
  )
}

function ConnectionForm({ draft, setDraft, err, onSave, onCancel }: { draft: Draft; setDraft: (d: Draft) => void; err: string; onSave: () => void; onCancel: () => void }) {
  const t = template(draft.kind)
  const secretKeys = Array.from(new Set([...t.fields.filter(f => f.secret).map(f => f.key), ...Object.keys(draft.secrets)]))
  const [newSecret, setNewSecret] = useState('')
  return (
    <div className="card connform" onKeyDown={e => { if (e.key === 'Escape') onCancel() }}>
      <h3>{draft.id ? `Edit ${draft.name}` : 'New connection'}</h3>
      <div className="grid2">
        <label className="fld">Name<input autoFocus value={draft.name} placeholder="crm-db" onChange={e => setDraft({ ...draft, name: e.target.value })} /></label>
        <label className="fld">Kind<select value={draft.kind} onChange={e => setDraft({ ...draft, kind: e.target.value })}>{TEMPLATES.map(x => <option key={x.kind} value={x.kind}>{x.label}</option>)}</select></label>
      </div>
      <label className="fld">Description<input value={draft.description} placeholder="What it connects to" onChange={e => setDraft({ ...draft, description: e.target.value })} /></label>
      <div className="grid2">
        {t.fields.filter(f => !f.secret).map(f => <label key={f.key} className="fld">{f.key}
          <input value={String(getPath(draft.config, f.key) ?? '')} placeholder={f.hint} onChange={e => setDraft({ ...draft, config: setPath(draft.config, f.key, coerce(e.target.value)) })} /></label>)}
        {secretKeys.map(k => {
          const f = t.fields.find(x => x.key === k)
          const v = draft.secrets[k]
          return <label key={k} className="fld">{k} <span className="chip">secret</span>
            <input type="password" autoComplete="new-password" value={v ?? ''} placeholder={f?.hint ?? (v === null ? 'removed on save' : '')}
              onFocus={e => { if (v === MASK) e.currentTarget.select() }} onChange={e => setDraft({ ...draft, secrets: { ...draft.secrets, [k]: e.target.value } })} /></label>
        })}
      </div>
      <div className="row"><input placeholder="another secret setting, e.g. token" value={newSecret} onChange={e => setNewSecret(e.target.value)} />
        <button disabled={!newSecret.trim() || newSecret in draft.secrets} onClick={() => { setDraft({ ...draft, secrets: { ...draft.secrets, [newSecret.trim()]: '' } }); setNewSecret('') }}>Add secret setting</button></div>
      <label className="fld">Other settings (JSON)<textarea rows={4} spellCheck={false} value={draft.extra} onChange={e => setDraft({ ...draft, extra: e.target.value })} /></label>
      <p className="muted">A task that names this connection keeps its own values; empty ones are filled from here. Secret settings left as {MASK} keep their saved value; clear one to remove it.</p>
      {err && <p className="error">{err}</p>}
      <div className="row"><button className="primary" disabled={!draft.name.trim()} onClick={onSave}>{draft.id ? 'Save connection' : 'Create connection'}</button><button onClick={onCancel}>Cancel</button></div>
    </div>
  )
}
