export type Json = any

const token = () => localStorage.getItem('aintegra_token') ?? ''

/** EventSource cannot send headers, so the token travels in the query string. */
export function sse(url: string): EventSource {
  const t = token()
  return new EventSource(t ? url + (url.includes('?') ? '&' : '?') + 'token=' + encodeURIComponent(t) : url)
}

async function req(method: string, url: string, body?: Json): Promise<Json> {
  const headers: Record<string, string> = body === undefined ? {} : { 'content-type': 'application/json' }
  if (token()) headers.authorization = 'Bearer ' + token()
  const r = await fetch(url, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) })
  if (r.status === 401) {
    const t = prompt('This server requires an API token:')
    if (t) { localStorage.setItem('aintegra_token', t); return req(method, url, body) }
  }
  const text = await r.text()
  let data: Json = null
  if (text) {
    try { data = JSON.parse(text) } catch {
      // a proxy or the browser can answer with HTML or plain text: report it instead of a JSON parse error
      if (!r.ok) throw new Error(`${r.status} ${r.statusText}: ${text.slice(0, 200)}`)
      data = text
    }
  }
  if (!r.ok) throw new Error(data?.error?.message ?? `${r.status} ${r.statusText}`)
  return data
}
export const api = {
  get: (u: string) => req('GET', u),
  post: (u: string, b: Json = {}) => req('POST', u, b),
  put: (u: string, b: Json) => req('PUT', u, b),
  del: (u: string) => req('DELETE', u),
}

export interface AgentDesc { type_id: string; label: string; category: string; description: string; config_schema: Json; implemented: boolean; backend: string }
export interface ExecSummary { id: string; workflow_id: string; workflow_name: string; version: number; env: string; trigger: string; status: string; started_at: string; duration_ms?: number; uses_mocks: boolean; error?: Json; input: Json; output?: Json }
export interface TaskRun { id: string; parent_id: string | null; node_id: string; label: string; agent_type: string; iteration: number | null; status: string; attempt: number; is_mock: boolean; duration_ms?: number; offset_ms?: number; input?: Json; output?: Json; error?: Json }
export interface ExecEvent { seq: number; ts: string; task_run_id: string | null; task_id: string | null; level: string; kind: string; data: Json }
