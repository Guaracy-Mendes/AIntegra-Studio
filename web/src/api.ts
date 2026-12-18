export type Json = any

const token = () => localStorage.getItem('aintegra_token') ?? ''

/** EventSource cannot send headers, so the token travels in the query string. */
export function sse(url: string): EventSource {
  const t = token()
  return new EventSource(t ? url + (url.includes('?') ? '&' : '?') + 'token=' + encodeURIComponent(t) : url)
}

/** An API error that keeps the HTTP status and the error code, so callers can react to 412 STALE_WRITE and the like. */
export class ApiError extends Error {
  constructor(message: string, public status: number, public code?: string, public data?: Json) { super(message) }
}

/** The `etag` of the last response, per URL, for callers that send If-Match. */
export const etags = new Map<string, string>()

async function req(method: string, url: string, body?: Json, extra: Record<string, string> = {}): Promise<Json> {
  const headers: Record<string, string> = body === undefined ? { ...extra } : { 'content-type': 'application/json', ...extra }
  if (token()) headers.authorization = 'Bearer ' + token()
  const r = await fetch(url, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) })
  if (r.status === 401) {
    const t = prompt('This server requires an API token:')
    if (t) { localStorage.setItem('aintegra_token', t); return req(method, url, body, extra) }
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
  if (!r.ok) throw new ApiError(data?.error?.message ?? `${r.status} ${r.statusText}`, r.status, data?.error?.code, data)
  const tag = r.headers.get('etag')
  if (tag) etags.set(url, tag)
  return data
}
export const api = {
  get: (u: string) => req('GET', u),
  post: (u: string, b: Json = {}) => req('POST', u, b),
  put: (u: string, b: Json, headers?: Record<string, string>) => req('PUT', u, b, headers),
  postWith: (u: string, b: Json, headers: Record<string, string>) => req('POST', u, b, headers),
  del: (u: string) => req('DELETE', u),
}

export interface AgentDesc { type_id: string; label: string; category: string; description: string; config_schema: Json; implemented: boolean; backend: string }
export interface Connection { id: string; name: string; kind: string; description: string; config: Json; secrets: Record<string, string>; used_by?: string[]; updated_at?: string }
export interface ExecSummary { id: string; workflow_id: string; workflow_name: string; version: number; env: string; trigger: string; status: string; started_at: string; duration_ms?: number; uses_mocks: boolean; error?: Json; input: Json; output?: Json; resumable?: boolean; resumed_at?: string | null }
export interface TaskRun { id: string; parent_id: string | null; node_id: string; label: string; agent_type: string; iteration: number | null; status: string; attempt: number; is_mock: boolean; duration_ms?: number; offset_ms?: number; input?: Json; output?: Json; error?: Json }
export interface ExecEvent { seq: number; ts: string; task_run_id: string | null; task_id: string | null; level: string; kind: string; data: Json }
