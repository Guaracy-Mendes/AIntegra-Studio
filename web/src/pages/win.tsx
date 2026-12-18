import { useState } from 'react'

/** Title bar of a floating window: drag to move, double-click or the button to maximize, Esc or × to close. */
export function WinHead({ title, sub, max, onMax, start, onClose }: { title: string; sub?: string; max: boolean; onMax: () => void; start: (e: React.MouseEvent) => void; onClose: () => void }) {
  return <div className="wh" onMouseDown={start} onDoubleClick={onMax}><b>{title}</b>{sub && <span className="muted">{sub}</span>}<span className="grow" />
    <button className="x" title={max ? 'Restore' : 'Maximize'} onMouseDown={e => e.stopPropagation()} onClick={onMax}>{max ? '❐' : '□'}</button>
    <button className="x" title="Close (Esc)" onMouseDown={e => e.stopPropagation()} onClick={onClose}>×</button></div>
}

/** Position and maximized state of a floating window. */
export function useDrag(init: { x: number; y: number }) {
  const [max, setMax] = useState(false)
  const [pos, setPos] = useState(init)
  const start = (e: React.MouseEvent) => {
    const ox = e.clientX - pos.x, oy = e.clientY - pos.y
    const mv = (m: MouseEvent) => setPos({ x: Math.max(0, m.clientX - ox), y: Math.max(0, m.clientY - oy) })
    const up = () => { removeEventListener('mousemove', mv); removeEventListener('mouseup', up) }
    if (!max) { addEventListener('mousemove', mv); addEventListener('mouseup', up) }
  }
  return { pos, start, max, toggle: () => setMax(m => !m), cls: max ? ' max' : '' }
}

