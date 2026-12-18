import { useEffect, useState } from 'react'
import { Workflows } from './pages/Workflows'
import { Designer } from './pages/Designer'
import { Executions } from './pages/Executions'
import { Catalog } from './pages/Catalog'
import { Variables } from './pages/Variables'
import { Connections } from './pages/Connections'
import { Deployments } from './pages/Deployments'
import { Admin } from './pages/Admin'
import { CommandPalette } from './CommandPalette'

export type Route = { page: 'workflows' } | { page: 'designer'; id: string } | { page: 'executions'; id?: string } | { page: 'catalog' } | { page: 'variables' } | { page: 'connections' } | { page: 'deployments' } | { page: 'admin' }

function parse(hash: string): Route {
  const p = hash.replace(/^#\/?/, '').split('/')
  if (p[0] === 'designer' && p[1]) return { page: 'designer', id: p[1] }
  if (p[0] === 'executions') return { page: 'executions', id: p[1] }
  if (p[0] === 'catalog') return { page: 'catalog' }
  if (p[0] === 'variables') return { page: 'variables' }
  if (p[0] === 'connections') return { page: 'connections' }
  if (p[0] === 'deployments') return { page: 'deployments' }
  if (p[0] === 'admin') return { page: 'admin' }
  return { page: 'workflows' }
}
export const go = (path: string) => { location.hash = '#/' + path }

export function App() {
  const [route, setRoute] = useState<Route>(parse(location.hash))
  useEffect(() => { const f = () => setRoute(parse(location.hash)); addEventListener('hashchange', f); return () => removeEventListener('hashchange', f) }, [])
  const nav = (page: string, label: string) => <a className={route.page === page ? 'on' : ''} href={`#/${page}`}>{label}</a>
  return (
    <div className="app">
      <header>
        <img src="/logo-mark.png" alt="" className="logo" /><b>AIntegra</b><span className="studio">Studio</span>
        <nav>{nav('workflows', 'Workflows')}{nav('executions', 'Executions')}{nav('catalog', 'API catalog')}{nav('variables', 'Variables')}{nav('connections', 'Connections')}{nav('deployments', 'Deployments')}{nav('admin', 'Admin')}</nav>
      </header>
      <main>
        {route.page === 'workflows' && <Workflows />}
        {route.page === 'designer' && <Designer key={route.id} id={route.id} />}
        {route.page === 'executions' && <Executions id={route.id} />}
        {route.page === 'catalog' && <Catalog />}
        {route.page === 'variables' && <Variables />}
        {route.page === 'connections' && <Connections />}
        {route.page === 'deployments' && <Deployments />}
        {route.page === 'admin' && <Admin />}
      </main>
      <CommandPalette />
    </div>
  )
}
