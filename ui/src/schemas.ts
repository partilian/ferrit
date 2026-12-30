// Which schemas of a connection the user does not want to see. The hidden ones are kept
// and not the shown ones, so that a new schema does not go unnoticed.

import type { Connection } from './api'
import { dialog, el } from './dom.ts'

const key = (id: number) => `hidden-schemas-${id}`

export function hidden(id: number): Set<string> {
  return new Set(JSON.parse(localStorage.getItem(key(id)) ?? '[]') as string[])
}

export function hide(id: number, names: Iterable<string>) {
  const list = [...names]
  if (list.length) localStorage.setItem(key(id), JSON.stringify(list))
  else localStorage.removeItem(key(id))
}

export const visible = (id: number, names: string[]) => { const not = hidden(id); return names.filter(name => !not.has(name)) }

/** Resolves with whether something was changed. */
export async function chooseSchemas(connection: Connection, names: string[], current: string | null): Promise<boolean> {
  const not = hidden(connection.id)
  const done = await dialog<boolean>(`Schemas of ${connection.name}`, close => {
    const boxes = names.map(name => {
      const box = el('input', { type: 'checkbox', checked: !not.has(name) })
      return { name, box, line: el('label', { className: 'check' }, box, name === current ? `${name}, current` : name) }
    })
    const search = el('input', { type: 'search', placeholder: 'Search', 'aria-label': 'Search schemas', autofocus: true, spellcheck: false })
    const count = el('span', { role: 'status' })
    const save = el('button', { className: 'main' }, 'Show')
    const update = () => {
      const chosen = boxes.filter(b => b.box.checked).length
      count.textContent = `${chosen} of ${names.length}`
      save.disabled = !chosen
    }
    // The buttons mean what the search has found
    const set = (on: (name: string) => boolean) => { for (const { name, box, line } of boxes) if (!line.hidden) box.checked = on(name); update() }
    search.addEventListener('input', () => {
      const text = search.value.trim().toLowerCase()
      for (const { name, line } of boxes) line.hidden = !name.toLowerCase().includes(text)
    })
    const submit = (e: Event) => {
      e.preventDefault()
      hide(connection.id, boxes.filter(b => !b.box.checked).map(b => b.name))
      close(true)
    }
    update()
    return [el('form', { onsubmit: submit },
      el('div', { className: 'schema-tools' }, search,
        el('button', { type: 'button', onclick: () => set(() => true) }, 'All'),
        el('button', { type: 'button', onclick: () => set(() => false) }, 'None'),
        ...(current !== null ? [el('button', { type: 'button', onclick: () => { search.value = ''; for (const { line } of boxes) line.hidden = false; set(name => name === current) } }, 'Only current')] : [])),
      el('div', { className: 'schema-list', role: 'group', 'aria-label': 'Schemas', onchange: update }, ...boxes.map(b => b.line)),
      el('footer', {}, count, el('span', { className: 'gap' }), el('button', { type: 'button', onclick: () => close() }, 'Close'), save))]
  })
  return done === true
}
