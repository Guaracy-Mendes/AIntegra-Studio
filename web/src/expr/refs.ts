/** `${…}` reference suggestions shared by the expression fields and the code editor (FE-11). */
export interface Suggestion { ref: string; kind: string; detail?: string }

let current: Suggestion[] = []
export function setSuggestions(s: Suggestion[]) { current = s }
export function getSuggestions() { return current }

/** The `${partial` being typed just before the caret, if any. */
export function partialRef(text: string, caret: number): { start: number; token: string } | null {
  const m = /\$\{([\w.\-[\]]*)$/.exec(text.slice(0, caret))
  return m ? { start: caret - m[1].length, token: m[1] } : null
}

export function filterSuggestions(token: string, list = current): Suggestion[] {
  const t = token.toLowerCase()
  const starts = list.filter(s => s.ref.toLowerCase().startsWith(t))
  const inside = t ? list.filter(s => !s.ref.toLowerCase().startsWith(t) && s.ref.toLowerCase().includes(t)) : []
  return [...starts, ...inside].slice(0, 14)
}

/** Field paths of a sample value: `a`, `a.b`, `items`, `items[0].sku` … */
export function samplePaths(v: unknown, prefix = '', depth = 0): { path: string; type: string; sample: unknown }[] {
  const out: { path: string; type: string; sample: unknown }[] = []
  if (depth > 6 || v === null || typeof v !== 'object') return out
  if (Array.isArray(v)) {
    if (v.length) { const p = `${prefix}[0]`; out.push({ path: p, type: kind(v[0]), sample: v[0] }); out.push(...samplePaths(v[0], p, depth + 1)) }
    return out
  }
  for (const [k, x] of Object.entries(v as Record<string, unknown>)) {
    const p = prefix ? `${prefix}.${k}` : k
    out.push({ path: p, type: kind(x), sample: x })
    out.push(...samplePaths(x, p, depth + 1))
  }
  return out
}

export function kind(v: unknown) { return v === null ? 'null' : Array.isArray(v) ? 'array' : typeof v }

/** Everything the designer knows that a reference can point at. */
export function buildSuggestions(o: { variables: { name: string; scope: string; secure: boolean }[]; workflowId: string; tasks: string[]; props: string[];
  body?: unknown; taskOutputs?: Record<string, unknown> }): Suggestion[] {
  const s: Suggestion[] = [
    { ref: 'body', kind: 'input', detail: 'the whole input body' },
    ...samplePaths(o.body).map(p => ({ ref: 'body.' + p.path.replace(/^\[/, '['), kind: 'input', detail: p.type })),
    { ref: 'item', kind: 'loop', detail: 'current item inside a loop' }, { ref: 'index', kind: 'loop', detail: 'current index inside a loop' },
    { ref: 'header.content-type', kind: 'header' },
  ]
  for (const p of o.props) s.push({ ref: 'prop.' + p, kind: 'property' })
  for (const v of o.variables) {
    if (v.secure) s.push({ ref: 'secret.' + v.name, kind: 'secret', detail: 'masked' })
    else if (v.scope === o.workflowId) s.push({ ref: 'var.' + v.name, kind: 'variable', detail: 'workflow' })
    else if (v.scope === 'global' || v.scope.startsWith('env:')) s.push({ ref: 'global.' + v.name, kind: 'variable', detail: v.scope })
  }
  for (const t of o.tasks) {
    s.push({ ref: `task.${t}.output`, kind: 'task output' })
    for (const p of samplePaths(o.taskOutputs?.[t])) s.push({ ref: `task.${t}.output.${p.path}`, kind: 'task output', detail: p.type })
  }
  s.push({ ref: 'env.', kind: 'environment', detail: 'process environment' })
  const seen = new Set<string>()
  return s.filter(x => !seen.has(x.ref) && seen.add(x.ref))
}
