import { useEffect, useMemo, useRef, useState } from 'react'
import { api } from './api'
import { go } from './App'

type Item = { label: string; hint: string; to: string }
const PAGES: Item[] = [
  { label: 'Workflows', hint: 'page', to: 'workflows' }, { label: 'Executions', hint: 'page', to: 'executions' },
  { label: 'API catalog', hint: 'page', to: 'catalog' }, { label: 'Variables', hint: 'page', to: 'variables' }, { label: 'Connections', hint: 'page', to: 'connections' }, { label: 'Deployments', hint: 'page', to: 'deployments' }, { label: 'Admin', hint: 'page', to: 'admin' },
]

/** Ctrl/Cmd+K: jump to a page, a workflow or a recent execution. */
export function CommandPalette() {
  const [open, setOpen] = useState(false)
  const [q, setQ] = useState('')
  const [sel, setSel] = useState(0)
  const [items, setItems] = useState<Item[]>(PAGES)
  const input = useRef<HTMLInputElement>(null)

  useEffect(() => {
    const f = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); setOpen(o => !o) }
      else if (e.key === 'Escape') setOpen(false)
    }
    addEventListener('keydown', f); return () => removeEventListener('keydown', f)
  }, [])

  useEffect(() => {
    if (!open) return
    setQ(''); setSel(0); setTimeout(() => input.current?.focus(), 0)
    Promise.all([api.get('/v1/workflows').catch(() => ({ items: [] })), api.get('/v1/executions?limit=15').catch(() => ({ items: [] }))]).then(([w, x]) =>
      setItems([...PAGES,
        ...(w.items ?? []).map((i: any) => ({ label: i.name, hint: 'workflow', to: `designer/${i.id}` })),
        ...(x.items ?? []).map((i: any) => ({ label: `${i.workflow_name} · ${i.status}`, hint: 'execution', to: `executions/${i.id}` }))]))
  }, [open])

  const shown = useMemo(() => items.filter(i => i.label.toLowerCase().includes(q.toLowerCase())).slice(0, 12), [items, q])
  const pick = (i?: Item) => { if (i) { go(i.to); setOpen(false) } }
  if (!open) return null
  return (
    <div className="palette-back" onMouseDown={() => setOpen(false)}>
      <div className="cmdk" role="dialog" aria-label="Command palette" onMouseDown={e => e.stopPropagation()}>
        <input ref={input} value={q} placeholder="Go to a page, workflow or execution…" onChange={e => { setQ(e.target.value); setSel(0) }}
          onKeyDown={e => {
            if (e.key === 'ArrowDown') { e.preventDefault(); setSel(s => Math.min(s + 1, shown.length - 1)) }
            else if (e.key === 'ArrowUp') { e.preventDefault(); setSel(s => Math.max(s - 1, 0)) }
            else if (e.key === 'Enter') pick(shown[sel])
          }} />
        <ul>{shown.map((i, n) => <li key={i.hint + i.to} className={n === sel ? 'on' : ''} onMouseEnter={() => setSel(n)} onClick={() => pick(i)}><span>{i.label}</span><em>{i.hint}</em></li>)}
          {!shown.length && <li className="none">Nothing matches “{q}”</li>}</ul>
      </div>
    </div>
  )
}
