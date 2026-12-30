import type { Column, Row } from './api'
import { dialog, el } from './dom'
import { type Edits, emptyEdits } from './edits'
import { type View, apply, emptyView, isActive } from './view'

/** The same as in the style sheet. */
const HEIGHT = 28
/** Browsers cannot scroll higher elements, so longer results move faster under the scroll bar. */
const MAX_HEIGHT = 16_000_000
const MAX_WIDTH = 420

/** A table that has elements only for the cells on the screen. */
export class Grid {
  private columns: Column[] = []
  /** What is shown, which is the same list as `all` without a sort or filter. */
  private rows: Row[] = []
  private all: Row[] = []
  private view: View = emptyView()
  private edits: Edits = emptyEdits()
  private editing: { finish(keep: boolean): void; top: number; left: number } | null = null
  private left: number[] = [0]
  private widths: number[] = []
  private head = el('div', { className: 'grid-head' })
  private body = el('div', { className: 'grid-body' })
  private space = el('div', { className: 'grid-space' }, this.head, this.body)
  private from: [number, number] | null = null
  private to: [number, number] = [0, 0]
  private frame = 0
  private measure = document.createElement('canvas').getContext('2d')!

  constructor(private box: HTMLElement, private wantMore: () => void, private actions: {
    sort(column: number): void
    /** With the cell under the pointer, or without a row on the names of the columns. */
    menu(e: MouseEvent, column: number, row: Row | null): void
    /** Somebody wants to change or see a value. */
    open(row: Row, column: number): void
    /** Somebody presses the key for new or for deleted rows. */
    add(): void
    remove(rows: Row[]): void
  }) {
    box.tabIndex = 0
    box.addEventListener('scroll', () => {
      // Bringing the cell into view scrolls too, and says so only after the field is open
      const { top, left } = this.editing ?? {}
      if (top !== box.scrollTop || left !== box.scrollLeft) this.finishEdit()
      this.later()
    })
    new ResizeObserver(() => this.later()).observe(box)
    box.addEventListener('pointerdown', e => this.press(e))
    box.addEventListener('pointermove', e => {
      const cell = e.buttons === 1 && this.from ? this.cellAt(e) : null
      if (cell) { this.to = cell; this.later() }
    })
    // Not `dblclick`: the first press draws the cells anew, and the browser counts only
    // clicks that end on the element they began on
    box.addEventListener('mousedown', e => { if (e.button === 0 && e.detail === 2) { e.preventDefault(); this.open(this.cellAt(e)) } })
    box.addEventListener('contextmenu', e => this.context(e))
    box.addEventListener('keydown', e => this.key(e))
    box.addEventListener('copy', e => this.copy(e))
  }

  show(columns: Column[], rows: Row[], view = emptyView(), edits = emptyEdits(), keepPlace = false) {
    this.finishEdit()
    this.edits = edits
    this.columns = columns
    this.all = rows
    this.view = view
    this.arrange()
    if (!keepPlace) {
      this.from = null
      this.box.scrollTop = this.box.scrollLeft = 0
    }
    this.measure.font = `13px ${getComputedStyle(document.body).getPropertyValue('--mono')}`
    this.widths = columns.map((column, i) => {
      const texts = rows.slice(0, 100).map(row => (row[i] ?? 'NULL').slice(0, 80))
      // With room for the arrow of a sorted column, and for the word in a new row
      const name = this.measure.measureText(`${column.name} ↑`)
      const width = Math.max(...texts.map(text => this.measure.measureText(text).width))
      return Math.min(Math.max(Math.ceil(Math.max(width, name.width)) + 24, 82), MAX_WIDTH)
    })
    this.place()
    this.box.replaceChildren(this.space)
    this.draw()
  }

  private place() {
    const number = Math.max(48, String(this.rows.length).length * 8 + 20)
    this.left = [number]
    for (const width of this.widths) this.left.push(this.left[this.left.length - 1] + width)
    this.space.style.width = `${this.left[this.left.length - 1]}px`
    this.space.style.height = `${Math.min(this.full, MAX_HEIGHT)}px`
  }

  /** More rows were read. */
  added() {
    this.arrange()
    this.place()
    this.later()
  }

  /** New rows stand above all others, whatever the table is sorted or filtered by. */
  private arrange() {
    const rows = apply(this.all, this.columns, this.view)
    this.rows = this.edits.added.length ? [...this.edits.added, ...rows] : rows
  }

  /** Rows that were read and pass the filter. */
  get shown() { return this.rows.length - this.edits.added.length }

  private get full() { return (this.rows.length + 1) * HEIGHT }

  /** How far the rows have moved up, in pixels of a table without a height limit. */
  private get offset() {
    const range = Math.min(this.full, MAX_HEIGHT) - this.box.clientHeight
    if (this.full <= MAX_HEIGHT || range <= 0) return this.box.scrollTop
    return this.box.scrollTop / range * (this.full - this.box.clientHeight)
  }

  private later() {
    this.frame ||= requestAnimationFrame(() => { this.frame = 0; this.draw() })
  }

  private draw() {
    if (!this.columns.length || !this.box.clientHeight) return
    const offset = this.offset
    const first = Math.max(0, Math.floor(offset / HEIGHT))
    const last = Math.min(this.rows.length, first + Math.ceil(this.box.clientHeight / HEIGHT) + 1)
    const { scrollLeft, clientWidth } = this.box
    let start = 0
    while (start < this.columns.length - 1 && this.left[start + 1] < scrollLeft) start++
    let end = start
    while (end < this.columns.length && this.left[end] < scrollLeft + clientWidth) end++

    const at = (i: number) => `left:${this.left[i]}px;width:${this.widths[i]}px`
    const heads = [el('span', { className: 'grid-number', style: `width:${this.left[0]}px` })]
    for (let i = start; i < end; i++) {
      const { name, type, numeric } = this.columns[i]
      const sort = this.view.sort?.column === i ? this.view.sort.down : undefined
      const grip = el('i', { onpointerdown: (e: Event) => this.resize(e as PointerEvent, i) })
      heads.push(el('span', { className: numeric ? 'cell number' : 'cell', style: at(i), title: `${type ? `${name}\n${type}` : name}\nA click sorts the rows`,
        role: 'columnheader', 'aria-sort': sort === undefined ? 'none' : sort ? 'descending' : 'ascending',
        onclick: (e: Event) => { if (e.target !== grip) this.actions.sort(i) } }, name, grip))
    }
    this.head.replaceChildren(...heads)

    const [r1, r2, c1, c2] = this.range() ?? [-1, -1, -1, -1]
    const lines = []
    const added = this.edits.added.length
    for (let r = first; r < last; r++) {
      const row = this.rows[r]
      const isNew = r < added
      const line = el('div', { className: `row${r % 2 ? ' odd' : ''}${isNew ? ' new' : ''}${this.edits.removed.has(row) ? ' gone' : ''}`, style: `top:${this.box.scrollTop + (r + 1) * HEIGHT - offset}px` })
      line.append(el('span', { className: 'grid-number', style: `width:${this.left[0]}px` }, isNew ? 'new' : String(r + 1 - added)))
      for (let i = start; i < end; i++) {
        const changed = this.edits.changes.get(row)
        const value = changed?.has(i) ? changed.get(i)! : row[i]
        const unset = isNew && !changed?.has(i)
        let name = 'cell'
        if (this.columns[i].numeric) name += ' number'
        if (value === null) name += ' null'
        if (changed?.has(i)) name += ' changed'
        if (r >= r1 && r <= r2 && i >= c1 && i <= c2) name += ' picked'
        line.append(el('span', { className: name, style: at(i) }, unset ? 'default' : value === null ? 'NULL' : value.slice(0, 300)))
      }
      lines.push(line)
    }
    this.body.replaceChildren(...lines)
    // Further rows would jump in between sorted ones, so then somebody has to ask for them
    if (last >= this.rows.length - 50 && !isActive(this.view)) this.wantMore()
  }

  private range(): [number, number, number, number] | null {
    if (!this.from) return null
    const [[a, b], [c, d]] = [this.from, this.to]
    return [Math.min(a, c), Math.max(a, c), Math.min(b, d), Math.max(b, d)]
  }

  private cellAt(e: MouseEvent): [number, number] | null {
    const box = this.box.getBoundingClientRect()
    const x = e.clientX - box.left + this.box.scrollLeft
    const row = Math.floor((e.clientY - box.top + this.offset) / HEIGHT) - 1
    if (e.clientY - box.top < HEIGHT || row < 0 || row >= this.rows.length || x >= this.left[this.columns.length]) return null
    return [row, Math.max(0, this.left.findLastIndex(left => left <= x))]
  }

  private press(e: PointerEvent) {
    // The scroll bars belong to the box too
    if (e.offsetX > this.box.clientWidth && e.target === this.box) return
    const cell = this.cellAt(e)
    if (!cell || e.button !== 0) return
    if (!e.shiftKey || !this.from) this.from = cell
    this.to = cell
    this.later()
  }

  private resize(e: PointerEvent, i: number) {
    e.stopPropagation()
    const start = e.clientX - this.widths[i]
    const move = (e: PointerEvent) => { this.widths[i] = Math.max(32, e.clientX - start); this.place(); this.later() }
    addEventListener('pointermove', move)
    addEventListener('pointerup', () => removeEventListener('pointermove', move), { once: true })
  }

  private key(e: KeyboardEvent) {
    if (e.ctrlKey && e.key === 'a' && this.rows.length) {
      this.from = [0, 0]
      this.to = [this.rows.length - 1, this.columns.length - 1]
    } else if (this.from && (e.key === 'F2' || e.key === 'Enter' && !e.ctrlKey)) {
      this.open(this.to)
    } else if (e.key === 'Insert' && !e.ctrlKey && !e.shiftKey) {
      this.actions.add()
    } else if (this.from && e.key === 'Delete') {
      this.actions.remove(this.selectedRows())
    } else if (this.from && e.key.startsWith('Arrow')) {
      const [r, c] = this.to
      const step = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] }[e.key]!
      this.to = [Math.min(Math.max(r + step[0], 0), this.rows.length - 1), Math.min(Math.max(c + step[1], 0), this.columns.length - 1)]
      if (!e.shiftKey) this.from = this.to
      this.reveal()
    } else return
    e.preventDefault()
    this.later()
  }

  private reveal() {
    const [r, c] = this.to
    const top = r * HEIGHT
    const room = this.box.clientHeight - 2 * HEIGHT
    const scale = this.full > MAX_HEIGHT ? (MAX_HEIGHT - this.box.clientHeight) / (this.full - this.box.clientHeight) : 1
    if (top < this.offset) this.box.scrollTop = top * scale
    else if (top > this.offset + room) this.box.scrollTop = (top - room) * scale
    if (this.left[c] - this.left[0] < this.box.scrollLeft) this.box.scrollLeft = this.left[c] - this.left[0]
    else if (this.left[c + 1] > this.box.scrollLeft + this.box.clientWidth) this.box.scrollLeft = this.left[c + 1] - this.box.clientWidth
  }

  /** Tab-separated, so that it can be pasted into a spreadsheet. */
  private copy(e: ClipboardEvent) {
    const range = this.range()
    if (!range) return
    const [r1, r2, c1, c2] = range
    const single = r1 === r2 && c1 === c2
    const text = (value: string | null) => {
      if (value === null) return ''
      return !single && /[\t\n\r"]/.test(value) ? `"${value.replaceAll('"', '""')}"` : value
    }
    const lines = this.selection().rows.map(row => row.map(text).join('\t'))
    e.clipboardData?.setData('text/plain', lines.join('\r\n'))
    e.preventDefault()
  }

  /** The marked cells, with the values as they are on the screen. */
  selection(): { columns: Column[]; rows: Row[] } {
    const [r1, r2, c1, c2] = this.range() ?? [0, -1, 0, -1]
    return { columns: this.columns.slice(c1, c2 + 1), rows: this.rows.slice(r1, r2 + 1).map(row => {
      const changed = this.edits.changes.get(row)
      return row.slice(c1, c2 + 1).map((value, i) => changed?.has(c1 + i) ? changed.get(c1 + i)! : value)
    }) }
  }

  /** The rows with a marked cell. */
  selectedRows(): Row[] {
    const [r1, r2] = this.range() ?? [0, -1]
    return this.rows.slice(r1, r2 + 1)
  }

  /** Brings the newest row into view and marks one of its cells. */
  showNew(column: number) {
    this.arrange()
    this.place()
    this.box.scrollTop = 0
    this.from = this.to = [0, column]
    this.reveal()
    this.box.focus({ preventScroll: true })
    this.later()
  }

  private context(e: MouseEvent) {
    e.preventDefault()
    if (!this.columns.length) return
    const box = this.box.getBoundingClientRect()
    const byKey = e.button !== 2
    if (!byKey && e.clientY - box.top < HEIGHT) {
      const x = e.clientX - box.left + this.box.scrollLeft
      const column = this.left.findLastIndex(left => left <= x)
      if (column >= 0 && column < this.columns.length) this.actions.menu(e, column, null)
      return
    }
    const cell = byKey ? this.from && this.to : this.cellAt(e)
    if (!cell) return
    const range = this.range()
    if (!range || cell[0] < range[0] || cell[0] > range[1] || cell[1] < range[2] || cell[1] > range[3]) {
      this.from = this.to = cell
      this.later()
    }
    this.actions.menu(e, cell[1], this.rows[cell[0]])
  }

  /** Changed values have to be drawn. */
  redraw() { this.later() }

  private open(cell: [number, number] | null) {
    if (cell) this.actions.open(this.rows[cell[0]], cell[1])
  }

  finishEdit(keep = true) { this.editing?.finish(keep) }

  /** A field over the cell. `done` gets the text if it was changed. */
  edit(row: Row, column: number, value: string, done: (value: string) => void) {
    this.finishEdit()
    const r = this.rows.indexOf(row)
    if (r < 0) return
    this.from = this.to = [r, column]
    this.reveal()
    this.draw()
    const input = el('input', {
      className: 'cell-input', value, spellcheck: false, autocomplete: 'off', 'aria-label': `New value of ${this.columns[column].name}`,
      style: `left:${this.left[column]}px;width:${Math.max(this.widths[column], 120)}px;top:${this.box.scrollTop + (r + 1) * HEIGHT - this.offset}px`,
    })
    const finish = (keep: boolean) => {
      if (!this.editing) return
      this.editing = null
      const inside = document.activeElement === input
      const text = input.value
      input.remove()
      if (inside) this.box.focus({ preventScroll: true })
      if (keep && text !== value) done(text)
      this.later()
    }
    // What happens in the field is not meant for the table around it
    for (const type of ['pointerdown', 'mousedown', 'pointermove', 'copy', 'contextmenu']) input.addEventListener(type, e => e.stopPropagation())
    input.addEventListener('blur', () => finish(true))
    input.addEventListener('keydown', e => {
      e.stopPropagation()
      const step = { Enter: [1, 0], Tab: [0, e.shiftKey ? -1 : 1] }[e.key]
      if (e.key !== 'Escape' && !step) return
      e.preventDefault()
      finish(e.key !== 'Escape')
      if (!step) return
      this.from = this.to = [Math.min(r + step[0], this.rows.length - 1), Math.min(Math.max(column + step[1], 0), this.columns.length - 1)]
      this.reveal()
    })
    this.space.append(input)
    this.editing = { finish, top: this.box.scrollTop, left: this.box.scrollLeft }
    input.focus({ preventScroll: true })
    input.select()
  }

  /** Shows a value completely. */
  showValue(name: string, value: string | null, note = '') {
    void dialog(name, close => [
      el('pre', { className: 'value', tabIndex: 0 }, value ?? 'NULL'), ...(note ? [el('p', { className: 'page-note' }, note)] : []),
      el('footer', {}, el('button', { type: 'button', onclick: () => close() }, 'Close')),
    ])
  }
}
