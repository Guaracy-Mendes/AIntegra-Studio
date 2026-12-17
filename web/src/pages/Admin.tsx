import { useEffect, useMemo, useState } from 'react'
import { api, AgentDesc } from '../api'

/** Two views for operators: the connector catalog (what runs today and what is planned) and the audit log. */
export function Admin() {
  const [agents, setAgents] = useState<AgentDesc[]>([])
  const [audit, setAudit] = useState<any[]>([])
  const [auditErr, setAuditErr] = useState('')
  const [q, setQ] = useState('')
  const [tab, setTab] = useState<'connectors' | 'audit'>('connectors')
  useEffect(() => { api.get('/v1/agents').then(r => setAgents(r.items ?? r)).catch(() => {}) }, [])
  useEffect(() => { if (tab === 'audit') api.get('/v1/audit').then(r => { setAudit(r.items); setAuditErr('') }).catch(e => setAuditErr(e.message)) }, [tab])
  const groups = useMemo(() => {
    const m = new Map<string, AgentDesc[]>()
    for (const a of agents.filter(a => (a.label + a.type_id + a.description).toLowerCase().includes(q.toLowerCase()))) m.set(a.category, [...(m.get(a.category) ?? []), a])
    return [...m.entries()]
  }, [agents, q])
  const ready = agents.filter(a => a.implemented).length
  return (
    <section className="page">
      <h1>Admin</h1>
      <div className="tabs"><button className={tab === 'connectors' ? 'on' : ''} onClick={() => setTab('connectors')}>Connectors</button><button className={tab === 'audit' ? 'on' : ''} onClick={() => setTab('audit')}>Audit log</button></div>
      {tab === 'connectors' && <>
        <p className="muted">{ready} of {agents.length} connector types run today. The rest are declared so designs can reference them, and fail validation at publish time.</p>
        <input placeholder="Filter connectors" value={q} onChange={e => setQ(e.target.value)} />
        {groups.map(([cat, list]) => (
          <div key={cat} className="card"><h3>{cat}</h3>
            <table><tbody>{list.map(a => <tr key={a.type_id}><td>{a.label}</td><td><code>{a.type_id}</code></td><td className="muted">{a.description}</td>
              <td>{a.implemented ? <span className="chip">available</span> : <span className="chip">planned</span>}{a.backend === 'camel' && <span className="chip">camel</span>}</td></tr>)}</tbody></table></div>))}
        {agents.length > 0 && groups.length === 0 && <p className="empty">No connector matches “{q}”.</p>}
      </>}
      {tab === 'audit' && (auditErr ? <p className="error">{auditErr}</p> : audit.length === 0 ? <p className="empty">Nothing recorded yet. Publishing, deploying and changing variables appear here.</p> : (
        <table><thead><tr><th>When</th><th>Who</th><th>Action</th><th>Target</th></tr></thead>
          <tbody>{audit.map((a, i) => <tr key={i}><td>{new Date(a.ts).toLocaleString()}</td><td>{a.actor}</td><td><code>{a.action}</code></td><td>{a.target}</td></tr>)}</tbody></table>))}
    </section>
  )
}
