import { useRef, useState } from 'react'
import { filterSuggestions, getSuggestions, partialRef, type Suggestion } from './refs'

/**
 * A text input or textarea that offers `${…}` references while typing (FE-11): properties, variables, secrets (masked),
 * task outputs and input fields. Arrow keys move, Enter or Tab inserts, Esc closes. A missing variable can be created inline.
 */
export function RefText({ value, onChange, multiline, rows, className, placeholder, spellCheck, onCreateVariable, title }: {
  value: string; onChange: (v: string) => void; multiline?: boolean; rows?: number; className?: string; placeholder?: string; spellCheck?: boolean; title?: string
  onCreateVariable?: (ref: string) => Promise<void> | void
}) {
  const ref = useRef<HTMLInputElement & HTMLTextAreaElement>(null)
  const [pop, setPop] = useState<{ start: number; token: string; items: Suggestion[]; i: number } | null>(null)
  const refresh = (text: string, caret: number) => {
    const p = partialRef(text, caret)
    if (!p) return setPop(null)
    const items = filterSuggestions(p.token)
    setPop({ ...p, items, i: 0 })
  }
  const creatable = (() => {
    if (!pop || !onCreateVariable) return null
    const m = /^(global|var|secret)\.([A-Za-z_][\w-]*)$/.exec(pop.token)
    return m && !getSuggestions().some(s => s.ref === pop.token) ? pop.token : null
  })()
  const accept = (s: string) => {
    const el = ref.current; if (!el || !pop) return
    const caret = el.selectionStart ?? value.length
    const close = value[caret] === '}' ? '' : '}'
    const next = value.slice(0, pop.start) + s + close + value.slice(caret)
    onChange(next); setPop(null)
    const at = pop.start + s.length + 1
    requestAnimationFrame(() => { el.focus(); el.setSelectionRange(at, at) })
  }
  const onKey = (e: React.KeyboardEvent) => {
    if (!pop) return
    const n = pop.items.length + (creatable ? 1 : 0)
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); setPop(null) }
    else if (!n) return
    else if (e.key === 'ArrowDown') { e.preventDefault(); setPop({ ...pop, i: (pop.i + 1) % n }) }
    else if (e.key === 'ArrowUp') { e.preventDefault(); setPop({ ...pop, i: (pop.i - 1 + n) % n }) }
    else if (e.key === 'Enter' || e.key === 'Tab') {
      e.preventDefault()
      if (pop.i < pop.items.length) accept(pop.items[pop.i].ref)
      else if (creatable) Promise.resolve(onCreateVariable!(creatable)).then(() => accept(creatable)).catch(() => {})
    }
  }
  const common = {
    ref, value, className, placeholder, title, spellCheck: spellCheck ?? false,
    onChange: (e: React.ChangeEvent<HTMLInputElement & HTMLTextAreaElement>) => { onChange(e.target.value); refresh(e.target.value, e.target.selectionStart ?? e.target.value.length) },
    onKeyDown: onKey,
    onClick: (e: React.MouseEvent<HTMLInputElement & HTMLTextAreaElement>) => refresh(value, e.currentTarget.selectionStart ?? value.length),
    onBlur: () => setTimeout(() => setPop(null), 150),
  }
  return (
    <span className="reftext">
      {multiline ? <textarea rows={rows} {...common} /> : <input {...common} />}
      {pop && (pop.items.length > 0 || creatable) && <ul className="refpop" role="listbox">
        {pop.items.map((s, k) => <li key={s.ref} role="option" aria-selected={k === pop.i} className={k === pop.i ? 'on' : ''} onMouseDown={e => { e.preventDefault(); accept(s.ref) }}>
          <code>{'${' + s.ref + '}'}</code><span className="muted">{s.kind}{s.detail ? ` · ${s.detail}` : ''}</span></li>)}
        {creatable && <li role="option" aria-selected={pop.i === pop.items.length} className={'create' + (pop.i === pop.items.length ? ' on' : '')}
          onMouseDown={e => { e.preventDefault(); Promise.resolve(onCreateVariable!(creatable)).then(() => accept(creatable)).catch(() => {}) }}>Create {creatable.startsWith('secret.') ? 'secret' : 'variable'} <code>{creatable.split('.')[1]}</code></li>}
      </ul>}
    </span>
  )
}
