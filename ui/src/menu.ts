import { el } from './dom.ts'

/** A label with what it does, or null for a line between groups. */
export type Entry = [string, () => void] | null

let close: (() => void) | null = null

/** Opens a menu at the pointer, or below the element if a key asked for it. */
export function openMenu(event: MouseEvent, entries: Entry[]) {
  event.preventDefault()
  close?.()
  if (!entries.length) return
  const before = document.activeElement as HTMLElement | null
  const box = el('div', { className: 'menu', role: 'menu' })
  const end = () => {
    box.remove()
    removeEventListener('pointerdown', outside, true)
    removeEventListener('blur', end)
    removeEventListener('resize', end)
    document.removeEventListener('wheel', end, true)
    close = null
  }
  const outside = (e: Event) => { if (!box.contains(e.target as Node)) end() }
  const items = () => [...box.querySelectorAll<HTMLElement>('button')]
  for (const entry of entries) {
    box.append(entry === null ? el('hr') : el('button', { type: 'button', role: 'menuitem', onclick: () => { end(); before?.focus(); entry[1]() } }, entry[0]))
  }
  box.addEventListener('pointermove', e => (e.target as HTMLElement).closest('button')?.focus())
  box.addEventListener('keydown', e => {
    const list = items()
    const at = list.indexOf(document.activeElement as HTMLElement)
    if (e.key === 'ArrowDown') list[(at + 1) % list.length].focus()
    else if (e.key === 'ArrowUp') list.at(at <= 0 ? -1 : at - 1)!.focus()
    else if (e.key === 'Escape' || e.key === 'Tab') { end(); before?.focus() }
    else return
    e.preventDefault()
    e.stopPropagation()
  })
  document.body.append(box)
  const from = (event.target as HTMLElement).getBoundingClientRect()
  const byKey = event.clientX === 0 && event.clientY === 0 || event.button !== 2 && event.detail === 0
  const [x, y] = byKey ? [from.left + 20, from.bottom] : [event.clientX, event.clientY]
  const size = box.getBoundingClientRect()
  box.style.left = `${Math.max(6, Math.min(x, innerWidth - size.width - 6))}px`
  box.style.top = `${Math.max(6, Math.min(y, innerHeight - size.height - 6))}px`
  close = end
  addEventListener('pointerdown', outside, true)
  addEventListener('blur', end)
  addEventListener('resize', end)
  document.addEventListener('wheel', end, true)
  items()[0].focus({ preventScroll: true })
}
