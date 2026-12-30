import { type Connection, type DbObject, type Kind, api } from './api'
import { type Entry, type Line, type State, comparable, diffLines, script, stateOf } from './diff'
import { el } from './dom'
import { KIND_ICONS, icon } from './icons'
import type { Page } from './sessions'

export interface ComparePlace { connection: Connection; session: number; schema: string }

const NAMES: Record<State, string> = { left: 'only left', right: 'only right', different: 'different', same: 'same', error: 'not readable' }
/** Lines around a change that stay visible. */
const AROUND = 4

const key = (place: ComparePlace) => `${place.connection.id}\n${place.schema}`
const label = (place: ComparePlace) => place.schema ? `${place.connection.name}, ${place.schema}` : place.connection.name

/** Compares the definitions of all objects of two schemas and changes nothing. */
export function comparePage(kind: Kind, places: () => ComparePlace[], first: { id: number; schema: string }, open: (place: ComparePlace, text: string) => void): Page {
  let entries: Entry[] = []
  let raw = new Map<Entry, string>()
  let compared: [ComparePlace, ComparePlace] | null = null
  let chosen: Entry | null = null
  let run = 0
  let running = false

  const select = (name: string) => el('select', { 'aria-label': name })
  const [left, right] = [select('Left schema'), select('Right schema')]
  const go = el('button', { type: 'button', className: 'main', onclick: () => running ? stop() : void compare() }, 'Compare')
  const same = el('input', { type: 'checkbox', onchange: () => draw() })
  const status = el('span', { role: 'status' })
  const make = el('button', { type: 'button', disabled: true, title: 'Opens statements that create what is missing on the right, without running them', onclick: () => {
    if (compared) open(compared[1], script(entries, raw, compared[0].schema, compared[1].schema, kind))
  } }, 'Open script')
  const list = el('div', { className: 'compare-list' })
  const text = el('div', { className: 'compare-text', tabIndex: 0, role: 'region', 'aria-label': 'Differences' })
  const node = el('section', { className: 'page compare', 'aria-label': 'Compare schemas' },
    el('header', {}, left, el('span', {}, 'with'), right, go, el('span', { className: 'gap' }), status,
      el('label', { className: 'check' }, same, 'Show equal ones'), make),
    el('div', { className: 'compare-body' }, list, text))

  function fill() {
    const all = places()
    const old = [left.value, right.value]
    for (const box of [left, right]) box.replaceChildren(...all.map(place => el('option', { value: key(place) }, label(place))))
    const start = `${first.id}\n${first.schema}`
    left.value = all.some(p => key(p) === old[0]) ? old[0] : start
    if (left.selectedIndex < 0) left.selectedIndex = 0
    // The same schema of another connection is what one mostly wants
    const other = all.find(p => key(p) === old[1]) ?? all.find(p => p.schema === first.schema && p.connection.id !== first.id) ?? all.find(p => key(p) !== left.value)
    if (other) right.value = key(other)
    go.disabled = !running && all.length < 2
    if (!entries.length && !running) {
      list.replaceChildren(el('p', { className: 'empty' }, all.length < 2 ? 'Connect to a second database of this kind, or create another schema.' : 'Choose two schemas, then compare them.'))
    }
  }

  function stop() {
    run++
    running = false
    go.textContent = 'Compare'
    status.textContent = 'Stopped, the list is not complete.'
    make.disabled = true
    draw()
  }

  async function compare() {
    const all = places()
    const [a, b] = [left, right].map(box => all.find(p => key(p) === box.value))
    if (!a || !b) return
    if (key(a) === key(b)) { status.textContent = 'Both sides are the same schema.'; return }
    const mine = ++run
    running = true
    compared = [a, b]
    entries = []
    raw = new Map()
    chosen = null
    make.disabled = true
    go.textContent = 'Stop'
    status.textContent = 'Reading the objects…'
    draw()
    try {
      // The definition of a table has its indexes
      const read = async (p: ComparePlace) => (await api.objects(p.session, p.schema)).filter(o => o.kind !== 'index')
      const [x, y] = await Promise.all([read(a), read(b)])
      const id = (o: DbObject) => `${o.kind} ${o.name}`
      const [inLeft, inRight] = [new Set(x.map(id)), new Set(y.map(id))]
      const objects = [...new Map([...x, ...y].map(o => [id(o), o])).values()].sort((p, q) => p.kind.localeCompare(q.kind) || p.name.localeCompare(q.name))
      for (const [i, object] of objects.entries()) {
        if (mine !== run) return
        status.textContent = `${i + 1} of ${objects.length}`
        const entry: Entry = { ...object }
        const define = async (p: ComparePlace, there: boolean) => there ? await api.ddl(p.session, p.schema, object.name, object.kind) : undefined
        // Both are waited for, so that an error of one does not leave the other behind
        const results = await Promise.allSettled([define(a, inLeft.has(id(object))), define(b, inRight.has(id(object)))])
        if (mine !== run) return
        const failed = results.find(r => r.status === 'rejected')
        const [l, r] = results.map(r => r.status === 'fulfilled' ? r.value : undefined)
        if (failed) entry.error = String(failed.reason)
        if (l !== undefined) { entry.left = comparable(l, a.schema, kind); raw.set(entry, l) }
        if (r !== undefined) entry.right = comparable(r, b.schema, kind)
        entries.push(entry)
        if (stateOf(entry) !== 'same' && entries.length % 10 === 0) draw()
      }
      const count = (state: State) => entries.filter(e => stateOf(e) === state).length
      const states = (['different', 'left', 'right', 'error', 'same'] as State[]).filter(count).map(state => `${count(state)} ${NAMES[state]}`)
      status.textContent = states.join(', ') || 'Both schemas are empty.'
      make.disabled = !count('left') && !count('different')
    } catch (error) {
      if (mine !== run) return
      status.textContent = ''
      entries = []
      text.replaceChildren(el('p', { className: 'empty bad' }, String(error)))
    }
    running = false
    go.textContent = 'Compare'
    draw()
  }

  function draw() {
    const shown = entries.filter(e => same.checked || stateOf(e) !== 'same')
    if (chosen && !shown.includes(chosen)) chosen = null
    chosen ??= shown[0] ?? null
    list.replaceChildren(...shown.map(entry => el('button', { type: 'button', 'aria-current': String(entry === chosen), title: entry.name, onclick: () => { chosen = entry; draw() } },
      icon(KIND_ICONS[entry.kind]), el('span', {}, entry.name), el('small', {}, NAMES[stateOf(entry)]))))
    if (!shown.length && entries.length && !running) list.append(el('p', { className: 'empty' }, 'There are no differences.'))
    if (!entries.length) { if (running) text.replaceChildren(); return }
    if (chosen) text.replaceChildren(...drawText(chosen))
    else text.replaceChildren()
  }

  function drawText(entry: Entry): HTMLElement[] {
    if (entry.error !== undefined) return [el('p', { className: 'empty bad' }, entry.error)]
    const whole = (t: string, sign: Line['sign']) => t.split('\n').map(text => ({ sign, text }))
    const lines = entry.left === undefined ? whole(entry.right!, '+') : entry.right === undefined ? whole(entry.left, '-') : diffLines(entry.left, entry.right)
    const near = lines.map((_, i) => lines.slice(Math.max(0, i - AROUND), i + AROUND + 1).some(l => l.sign !== ' '))
    const all = near.every(n => !n)
    const result: HTMLElement[] = []
    let skipped = 0
    const fold = () => { if (skipped) result.push(el('div', { className: 'fold' }, `  ${skipped} equal line${skipped === 1 ? '' : 's'}`)); skipped = 0 }
    lines.forEach(({ sign, text }, i) => {
      if (!all && !near[i]) { skipped++; return }
      fold()
      result.push(el('div', { className: sign === '-' ? 'minus' : sign === '+' ? 'plus' : '' }, `${sign} ${text}`))
    })
    fold()
    return result
  }

  return { node, shown: fill, hidden() {}, closed() { run++ } }
}
