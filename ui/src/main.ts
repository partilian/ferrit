import { getCurrentWindow } from '@tauri-apps/api/window'
import type { EditorState } from '@codemirror/state'
import { type Answer, type Column, type Connection, type EditTarget, type Kind, type Plan, type Row, type Settings, type Statement, type Table, api } from './api'
import { $, confirm, dialog, el } from './dom'
import { type Catalog, Editor } from './editor'
import { type Edits, copyOf, count, emptyEdits, forget, lost, note, obstacle, remove as removeRows, steps } from './edits'
import { askExport, askPassword, confirmEdits, confirmRisks, editConnection, editSettings, editValue } from './forms'
import { format } from './format'
import { Grid } from './grid'
import { drawIcons, icon } from './icons'
import { type Entry, openMenu } from './menu'
import { type Action, actionOf, chordOf, keysOf, reloads } from './keys'
import { namesAt, quoted, written } from './names'
import { drawPlan } from './plan'
import { type ComparePlace, comparePage } from './compare'
import { type Page, sessionsPage } from './sessions'
import { lookNowAndThen, offerUpdate } from './update'
import { editSnippets } from './snippets'
import { chooseSchemas, hidden, hide, visible } from './schemas'
import { Tree } from './tree'
import { type View, addOnly, emptyView, inserts, isActive, nextSort } from './view'

type Tab = 'result' | 'messages' | 'plan' | 'history'

/** One editor tab. It gets a session of its own with the first statement it runs. */
interface Sheet {
  title: string
  editor: EditorState
  /** Shown instead of the editor and the results. */
  page: Page | null
  session: number | null
  schema: string | null
  columns: Column[]
  rows: Row[]
  /** Sort and filter of the table. */
  view: View
  /** The statement the rows are from. */
  source: string
  /** New values, new rows and rows to delete that are not saved yet. */
  edits: Edits
  /** The table behind the rows, or why they cannot be changed. Asked for with the first change. */
  target: Promise<EditTarget | string> | null
  /** The rows and their old values before what was saved but not committed, for a rollback. */
  before: { rows: Row[]; old: Map<Row, Row> } | null
  more: boolean
  loading: boolean
  busy: boolean
  stop: boolean
  transaction: boolean
  status: string
  messages: HTMLElement[]
  plan: { plan: Plan; statement: Statement } | null
  tab: Tab
}

/** An open connection with its tabs. */
interface Desk {
  connection: Connection
  session: number
  server: string
  schemas: string[]
  schema: string | null
  /** Tables by schema, read once and again after changes. */
  catalogs: Map<string, Promise<Table[]>>
  sheets: Sheet[]
  sheet: Sheet
  closed: { title: string; text: string }[]
}

const desks = new Map<number, Desk>()
let connections: Connection[] = []
let desk: Desk | null = null
let settings: Settings
let tab: Tab = 'result'

const editor = new Editor($('editor'), () => saveSoon())
const grid = new Grid($('result'), () => void loadMore(), {
  sort: column => { if (desk) setView({ sort: nextSort(desk.sheet.view.sort, column) }) },
  menu: (e, column, row) => cellMenu(e, column, row),
  open: (row, column) => void openValue(row, column),
  add: () => void addRow(),
  remove: rows => void deleteRows(rows),
})
const tree = new Tree($('tree'), {
  session: id => desks.get(id)?.session,
  active: () => desk?.connection.id,
  schema: id => { const d = desks.get(id); return d?.sheet.schema ?? d?.schema },
  visible(id, names) {
    // The tree has just asked the server, so the list above the editor gets the news too
    const target = desks.get(id)
    if (target && target.schemas.join('\n') !== names.join('\n')) { target.schemas = [...names]; if (target === desk) draw() }
    return visible(id, names)
  },
  async chooseSchemas(connection) {
    const target = desks.get(connection.id)
    if (target && await chooseSchemas(connection, target.schemas, target.sheet.schema ?? target.schema)) { draw(); tree.show(connections) }
  },
  hideSchema(connection, name) {
    hide(connection.id, hidden(connection.id).add(name))
    draw()
    tree.show(connections)
  },
  connect: connection => void connect(connection),
  activate: connection => activate(desks.get(connection.id) ?? null),
  disconnect: connection => void disconnect(connection),
  sessions: connection => openSessions(desks.get(connection.id)),
  compare: (connection, schema) => openCompare(desks.get(connection.id), schema),
  refresh(connection) { const target = desks.get(connection.id); if (target) refresh(target) },
  copy: text => void copyText(text),
  insert(connection, path) {
    const target = desks.get(connection.id)
    if (!target) return
    activate(target)
    workSheet()
    editor.insert(path.map(part => written(part, connection.target.kind)).join('.'))
  },
  edit: connection => void edit(connection),
  remove: connection => void remove(connection),
  firstRows(connection, schema, table) {
    const target = desks.get(connection.id)
    if (!target) return
    activate(target)
    workSheet()
    const quote = (name: string) => quoted(name, connection.target.kind)
    const sql = `SELECT * FROM ${schema ? `${quote(schema)}.` : ''}${quote(table)}`
    void runAll(target, target.sheet, [{ start: 0, end: 0, sql, risk: null, reads: true }], false)
  },
  open(connection, title, text) {
    const target = desks.get(connection.id)
    if (!target) return
    activate(target)
    text().then(text => {
      if (desk !== target) return
      const same = target.sheets.find(sheet => sheet.title === title && (sheet === target.sheet ? editor.text : sheet.editor.doc.toString()) === text)
      if (same) showSheet(same)
      else addSheet(title, text)
    }, error => failure(`Cannot open ${title}`, error))
  },
})

// ---- Tabs

const storeKey = (id: number) => `sheets-${id}`

function newSheet(kind: Connection['target']['kind'], title: string, text = ''): Sheet {
  return {
    title, editor: editor.create(text, kind), page: null, session: null, schema: null, columns: [], rows: [], view: emptyView(), source: '', edits: emptyEdits(), target: null, before: null, more: false, loading: false,
    busy: false, stop: false, transaction: false, status: '', messages: [], plan: null, tab: 'result',
  }
}

/** The editor holds the newest state of the tab that is shown. */
function keepEditor() {
  if (desk && !desk.sheet.page) desk.sheet.editor = editor.view.state
}

function save() {
  clearTimeout(saving)
  if (!desk) return
  keepEditor()
  // What a page shows is old when the program starts again
  const sheets = desk.sheets.filter(sheet => !sheet.page)
  localStorage.setItem(storeKey(desk.connection.id), JSON.stringify({
    active: Math.max(0, sheets.indexOf(desk.sheet)), closed: desk.closed,
    sheets: sheets.map(sheet => ({ title: sheet.title, text: sheet.editor.doc.toString() })),
  }))
}

let saving = 0
function saveSoon() {
  clearTimeout(saving)
  saving = setTimeout(save, 300)
}

function restoreSheets(connection: Connection): Pick<Desk, 'sheets' | 'sheet' | 'closed'> {
  const kind = connection.target.kind
  const saved = JSON.parse(localStorage.getItem(storeKey(connection.id)) ?? 'null') as { active: number; closed: Desk['closed']; sheets: Desk['closed'] } | null
  // Version 0.1 had one text per connection
  const list = saved?.sheets.length ? saved.sheets : [{ title: 'Query 1', text: localStorage.getItem(`draft-${connection.id}`) ?? '' }]
  const sheets = list.map(({ title, text }) => newSheet(kind, title, text))
  return { sheets, sheet: sheets[saved?.active ?? 0] ?? sheets[0], closed: saved?.closed ?? [] }
}

function showSheet(sheet: Sheet) {
  if (!desk) return
  if (sheet !== desk.sheet) {
    keepEditor()
    desk.sheet = sheet
    editor.view.setState(sheet.editor)
    drawResult()
    tree.show(connections)
  }
  showTab(sheet.tab)
  draw()
  if (!sheet.page) editor.view.focus()
  saveSoon()
}

// ---- Tabs with a page instead of an editor

let page: Page | null = null
function drawPage() {
  const next = desk?.sheet.page ?? null
  if (next === page) return
  page?.hidden()
  page = next
  document.body.classList.toggle('paged', page !== null)
  $('page').hidden = page === null
  $('page').replaceChildren(...(page ? [page.node] : []))
  page?.shown()
}

/** Goes to a tab with an editor, for everything that needs one. */
function workSheet() {
  if (!desk?.sheet.page) return
  const sheet = desk.sheets.findLast(s => !s.page)
  if (sheet) showSheet(sheet)
  else addSheet()
}

function addPage(target: Desk, title: string, page: Page) {
  const sheet = newSheet(target.connection.target.kind, title)
  sheet.schema = target.sheet.schema
  sheet.page = page
  target.sheets.push(sheet)
  activate(target)
  showSheet(sheet)
}

function openText(target: Desk, title: string, text: string) {
  activate(target)
  addSheet(title, text)
}

function openSessions(target = desk ?? undefined) {
  if (!target || target.connection.target.kind === 'sqlite') return
  activate(target)
  const old = target.sheets.find(sheet => sheet.page && sheet.title === 'Sessions')
  if (old) return showSheet(old)
  addPage(target, 'Sessions', sessionsPage(target.connection, target.session, { copy: text => void copyText(text), open: text => openText(target, 'Statement', text) }))
}

function openCompare(target = desk ?? undefined, schema: string | null = null) {
  if (!target) return
  const kind = target.connection.target.kind
  const places = () => [...desks.values()].filter(d => d.connection.target.kind === kind).flatMap((d): ComparePlace[] => {
    const names = kind === 'sqlite' ? [''] : visible(d.connection.id, d.schemas)
    return names.map(name => ({ connection: d.connection, session: d.session, schema: name }))
  })
  const first = schema ?? target.sheet.schema ?? target.schema ?? ''
  addPage(target, 'Compare', comparePage(kind, places, { id: target.connection.id, schema: first }, (place, text) => {
    const other = desks.get(place.connection.id)
    if (other) openText(other, 'Changes', text)
  }))
}

function addSheet(title?: string, text = '') {
  if (!desk) return
  const used = desk.sheets.map(s => Number(/^Query (\d+)$/.exec(s.title)?.[1] ?? 0))
  let next = 1
  while (used.includes(next)) next++
  const sheet = newSheet(desk.connection.target.kind, title ?? `Query ${next}`, text)
  // The schema one works in should not change with a new tab
  sheet.schema = desk.sheet.schema
  desk.sheets.push(sheet)
  showSheet(sheet)
}

async function closeSheet(sheet: Sheet) {
  const target = desk
  if (!target) return
  if (sheet.transaction && !await confirm('Uncommitted changes', `${sheet.title} has a transaction that is not committed. Closing the tab discards its changes.`, 'Discard and close')) return
  if (!await mayLose([sheet], 'Closing the tab discards them.', 'Discard and close')) return
  if (sheet.busy && !await confirm('Statement is running', `${sheet.title} is still running a statement. Closing the tab stops it.`, 'Stop and close')) return
  keepEditor()
  const at = target.sheets.indexOf(sheet)
  if (at < 0) return
  const text = sheet.editor.doc.toString()
  if (text.trim()) target.closed = [...target.closed, { title: sheet.title, text }].slice(-10)
  sheet.page?.closed?.()
  sheet.stop = true
  if (sheet.session !== null) void api.closeTab(sheet.session)
  target.sheets.splice(at, 1)
  if (!target.sheets.length) target.sheets.push(newSheet(target.connection.target.kind, 'Query 1'))
  if (target !== desk) return
  if (sheet === target.sheet) {
    target.sheet = target.sheets[Math.min(at, target.sheets.length - 1)]
    editor.view.setState(target.sheet.editor)
    drawResult()
    showTab(target.sheet.tab)
  }
  draw()
  save()
}

function reopenSheet() {
  const last = desk?.closed.pop()
  if (last) addSheet(last.title, last.text)
}

function drawSheets() {
  const nodes = (desk?.sheets ?? []).map(sheet => el('div', {
    className: 'sheet', role: 'tab', tabIndex: 0, 'aria-selected': String(sheet === desk?.sheet), title: sheet.title,
    onclick: () => showSheet(sheet),
    onkeydown: (e: Event) => { if ((e as KeyboardEvent).key === 'Enter' && e.target === e.currentTarget) showSheet(sheet) },
    onauxclick: (e: Event) => { if ((e as MouseEvent).button === 1) void closeSheet(sheet) },
  }, el('span', {}, sheet.title), ...(sheet.busy ? [el('small', {}, 'running')] : sheet.transaction ? [el('small', {}, 'not committed')] : []),
  el('button', { type: 'button', 'aria-label': `Close ${sheet.title}`, title: withKeysOf('Close', 'close-tab'), onclick: (e: Event) => { e.stopPropagation(); void closeSheet(sheet) } }, '×')))
  if (desk) nodes.push(el('button', { id: 'add-sheet', type: 'button', 'aria-label': 'New tab', title: withKeysOf('New tab', 'new-tab'), onclick: () => addSheet() }, '+') as unknown as HTMLDivElement)
  $('sheets').replaceChildren(...nodes)
}

function catalogOf(target: Desk): Catalog {
  return {
    kind: target.connection.target.kind,
    get schemas() { return target.schemas },
    get shown() { return visible(target.connection.id, target.schemas) },
    tables(schema = target.sheet.schema ?? target.schema ?? '') {
      let tables = target.catalogs.get(schema)
      if (!tables) {
        tables = api.catalog(target.session, schema)
        target.catalogs.set(schema, tables)
        tables.catch(() => target.catalogs.delete(schema))
      }
      return tables
    },
  }
}

const number = (value: number) => value.toLocaleString('en-US')
const plural = (count: number, one: string) => `${number(count)} ${one}${count === 1 ? '' : 's'}`
const time = (ms: number) => ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`
const short = (sql: string) => sql.replace(/\s+/g, ' ').slice(0, 160)

// ---- Drawing

function draw() {
  const sheet = desk?.sheet
  const connected = desk !== null
  const busy = sheet?.busy ?? false
  const paged = !!sheet?.page
  const { production, target } = desk?.connection ?? {}
  document.body.dataset.color = desk?.connection.color ?? ''
  document.body.classList.toggle('connected', connected)
  $('where-name').textContent = desk ? desk.connection.name : 'Not connected'
  $('where-server').replaceChildren(...(desk ? [production ? el('b', {}, 'Production, ') : '', [desk.server, target?.read_only && 'read-only'].filter(Boolean).join(', ')] : []))
  const enable = (id: string, on: boolean) => { $<HTMLButtonElement>(id).disabled = !on }
  enable('run', connected && !busy && !paged)
  enable('run-all', connected && !busy && !paged)
  enable('explain', connected && !busy && !paged)
  enable('format', connected && !paged)
  enable('side-sessions', connected && target?.kind !== 'sqlite')
  enable('side-compare', connected)
  enable('cancel', busy)
  enable('commit', !busy && !!sheet?.transaction)
  enable('rollback', !busy && !!sheet?.transaction)
  enable('export', !busy && !!sheet?.columns.length)
  document.body.classList.toggle('transaction', sheet?.transaction ?? false)
  const schema = $<HTMLSelectElement>('schema')
  schema.disabled = busy
  $('schema-label').hidden = !desk?.schemas.length || paged
  const current = sheet?.schema ?? desk?.schema
  // The schema one works in is listed even if it is hidden
  const shownSchemas = desk ? visible(desk.connection.id, desk.schemas) : []
  if (desk) schema.replaceChildren(...desk.schemas.filter(name => shownSchemas.includes(name) || name === current).map(name => el('option', { value: name, selected: name === current }, name)))
  $('status').textContent = `${sheet?.transaction ? 'Uncommitted changes. ' : ''}${sheet?.status ?? ''}`
  drawSheets()
  drawPage()
  void getCurrentWindow().setTitle(desk ? `${desk.connection.name} - Ferrit` : 'Ferrit')
}

function drawResult() {
  const sheet = desk?.sheet
  if (sheet?.columns.length) grid.show(sheet.columns, sheet.rows, sheet.view, sheet.edits)
  else {
    grid.show([], [])
    $('result').replaceChildren(el('p', { className: 'empty' }, desk ? 'Rows of a query appear here.' : 'Connect to a database on the left, then run a query.'))
  }
  $<HTMLInputElement>('filter').value = sheet?.view.text ?? ''
  drawView()
  drawMessages()
  drawPlanOf(sheet)
}

// ---- Sort, filter and menu of the table

function setView(change: Partial<View>) {
  const sheet = desk?.sheet
  if (!sheet?.columns.length) return
  Object.assign(sheet.view, change)
  // Without a change it is only drawn anew, and stays where it is
  grid.show(sheet.columns, sheet.rows, sheet.view, sheet.edits, !Object.keys(change).length)
  drawView()
}

/** Says what the table leaves out, so that nobody takes a part for the whole. */
function drawView() {
  const sheet = desk?.sheet
  const rows = tab === 'result' && !!sheet?.columns.length
  $('filter').hidden = $('add-row').hidden = !rows
  const bar = $('view-bar')
  drawEdits(rows ? sheet : undefined)
  bar.hidden = !rows || !isActive(sheet.view)
  if (bar.hidden || !sheet) return
  const { view, columns, more } = sheet
  const chip = (text: string, act: () => void) => el('button', { type: 'button', className: 'chip', title: 'Remove', onclick: act }, text, icon('close'))
  const loaded = number(sheet.rows.length)
  const chips = view.only.map(o => chip(`${columns[o.column].name} ${o.not ? 'is not' : 'is'} ${o.value === null ? 'NULL' : short(o.value).slice(0, 40) || 'empty'}`, () => setView({ only: view.only.filter(other => other !== o) })))
  if (view.sort) chips.unshift(chip(`Sorted by ${columns[view.sort.column].name}, ${view.sort.down ? 'falling' : 'rising'}`, () => setView({ sort: null })))
  const filtered = view.only.length > 0 || view.text.trim() !== ''
  bar.replaceChildren(...chips, el('span', { role: 'status' }, `${filtered ? `${number(grid.shown)} of ${loaded}` : loaded} ${more ? 'loaded ' : ''}rows`),
    ...(more ? [el('span', { className: 'warn' }, 'The query has more.'), el('button', { type: 'button', disabled: sheet.busy, onclick: () => void loadAll() }, 'Load more')] : []),
    el('span', { className: 'gap' }), el('button', { type: 'button', onclick: () => { $<HTMLInputElement>('filter').value = ''; setView(emptyView()) } }, 'Reset'))
}

// ---- Changing values

const value = (sheet: Sheet, row: Row, column: number) => { const cells = sheet.edits.changes.get(row); return cells?.has(column) ? cells.get(column)! : row[column] }

function editTarget(target: Desk, sheet: Sheet): Promise<EditTarget | string> {
  return sheet.target ??= (async () => {
    if (target.connection.target.read_only) return 'The connection is read-only.'
    // The database tells the table of each column, but not that a table was read twice
    const { tables, local } = namesAt(sheet.source, 0, target.connection.target.kind)
    if (tables.length !== 1 || local.length) return 'Values can be changed only if the query reads from one table.'
    try { return await api.editTarget(sheet.session!, sheet.columns.map(c => c.origin ?? null)) }
    catch (error) { return `${String(error).replace(/^./, c => c.toUpperCase())}.` }
  })()
}

/** Resolves with the table if this value can be changed, or with the reason why not. */
async function changeable(target: Desk, sheet: Sheet, row: Row, column: number): Promise<EditTarget | string> {
  if (sheet.session === null) return 'The connection is closed.'
  const found = await editTarget(target, sheet)
  if (sheet.edits.removed.has(row)) return 'The row is going to be deleted.'
  return typeof found === 'string' ? found : obstacle(found, sheet.columns, row, column, target.connection.target.kind, sheet.edits.added.includes(row)) ?? found
}

function setValue(sheet: Sheet, row: Row, column: number, next: string | null) {
  note(sheet.edits, row, column, next)
  if (desk?.sheet === sheet) { grid.redraw(); drawView() }
}

/** Opens a value for a change, in the cell or in a window if it is long. */
async function openValue(row: Row, column: number, large = false) {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet || sheet.busy) return
  const { columns } = sheet
  const found = await changeable(target, sheet, row, column)
  if (!shown(target, sheet) || sheet.columns !== columns || sheet.busy) return
  const old = value(sheet, row, column)
  if (typeof found === 'string') return grid.showValue(columns[column].name, old, `This value cannot be changed here. ${found}`)
  if (!large && (old === null || old.length <= 200 && !/[\r\n]/.test(old))) return grid.edit(row, column, old ?? '', next => setValue(sheet, row, column, next))
  const next = await editValue(columns[column].name, old, found.columns[column]!.nullable)
  if (next && sheet.columns === columns) setValue(sheet, row, column, next.value)
}

async function setNull(row: Row, column: number) {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet || sheet.busy) return
  const { columns } = sheet
  const found = await changeable(target, sheet, row, column)
  if (sheet.columns !== columns) return
  if (typeof found === 'string') return failure('Cannot change the value', found)
  if (!found.columns[column]!.nullable) return failure('Cannot change the value', `${columns[column].name} must have a value.`)
  setValue(sheet, row, column, null)
}

/** Adds an empty row, or a copy of one. */
async function addRow(from?: Row) {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet?.columns.length || sheet.busy) return
  const { columns } = sheet
  const found = sheet.session === null ? 'The connection is closed.' : await editTarget(target, sheet)
  if (!shown(target, sheet) || sheet.columns !== columns || sheet.busy) return
  if (typeof found === 'string') return failure('Cannot add a row', found)
  grid.finishEdit()
  const row: Row = columns.map(() => null)
  const kind = target.connection.target.kind
  sheet.edits.added.unshift(row)
  if (from) {
    // What a new row leaves to its defaults, its copy does too
    const set = sheet.edits.added.includes(from) ? sheet.edits.changes.get(from) ?? new Map() : null
    for (const [column, next] of copyOf(found, columns, from, i => value(sheet, from, i), kind)) if (!set || set.has(column)) note(sheet.edits, row, column, next)
  }
  const settable = columns.findIndex((_, i) => !obstacle(found, columns, row, i, kind, true))
  // The key often comes from the database, so begin behind it
  const first = columns.findIndex((_, i) => !found.columns[i]?.primary_key && !obstacle(found, columns, row, i, kind, true))
  grid.showNew(Math.max(first < 0 ? settable : first, 0))
  drawView()
}

async function deleteRows(rows: Row[]) {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet || sheet.busy || !rows.length) return
  const { columns } = sheet
  const found = sheet.session === null ? 'The connection is closed.' : await editTarget(target, sheet)
  if (!shown(target, sheet) || sheet.columns !== columns || sheet.busy) return
  const reason = typeof found === 'string' ? found : rows.filter(row => !sheet.edits.added.includes(row)).map(row => lost(found, row)).find(Boolean)
  if (reason) return failure(rows.length === 1 ? 'Cannot delete the row' : 'Cannot delete the rows', reason)
  grid.finishEdit()
  removeRows(sheet.edits, rows)
  grid.show(columns, sheet.rows, sheet.view, sheet.edits, true)
  drawView()
}

function drawEdits(sheet?: Sheet) {
  const bar = $('edit-bar')
  const n = sheet && count(sheet.edits)
  bar.hidden = !n?.all
  if (!sheet || !n?.all) return
  const what = [...(n.values ? [`${plural(n.values, 'change')} in ${plural(n.rows, 'row')}`] : []), ...(n.added ? [plural(n.added, 'new row')] : []), ...(n.removed ? [`${plural(n.removed, 'row')} to delete`] : [])]
  bar.replaceChildren(el('span', { role: 'status', className: 'warn' }, `${what.join(', ')}, not saved`),
    el('button', { type: 'button', className: 'main', disabled: sheet.busy, onclick: () => void saveChanges() }, 'Review and save'),
    el('button', { type: 'button', disabled: sheet.busy, onclick: () => { grid.finishEdit(false); sheet.edits = emptyEdits(); setView({}) } }, 'Discard'))
}

async function saveChanges() {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet || sheet.busy || !count(sheet.edits).all) return
  grid.finishEdit()
  const found = await editTarget(target, sheet)
  if (typeof found === 'string') return failure('Cannot save', found)
  const { connection } = target
  const { rows, edits } = sheet
  const plan = steps(found, sheet.columns, edits, connection.target.kind)
  if (!plan.length || !await confirmEdits(connection, plan, connection.target.autocommit && !sheet.transaction)) return
  if (sheet.busy || sheet.rows !== rows || sheet.edits !== edits) return failure('Nothing was saved', 'The result has changed in the meantime.')
  const open = sheet.more
  sheet.more = false
  await whileBusy(target, sheet, 'Saving', async () => {
    try {
      const done = await api.saveRows(sheet.session!, plan.map(({ sql, read }) => ({ sql, read })))
      if (done.in_transaction) sheet.before ??= { rows: [...rows], old: new Map() }
      const fresh: Row[] = []
      plan.forEach(({ kind, row, columns }, i) => {
        if (kind === 'delete') return
        if (done.in_transaction && kind === 'update' && !sheet.before!.old.has(row)) sheet.before!.old.set(row, [...row])
        // The database may have made something else of a value
        const values = done.rows[i]
        if (values) columns.forEach((column, n) => { row[column] = values[n] })
        else for (const [column, next] of edits.changes.get(row) ?? []) row[column] = next
        if (kind === 'insert') fresh.push(row)
      })
      // The same list, because others remember it
      const rest = rows.filter(row => !edits.removed.has(row))
      rows.length = 0
      for (const row of fresh) rows.push(row)
      for (const row of rest) rows.push(row)
      sheet.edits = emptyEdits()
      sheet.transaction = done.in_transaction
      sheet.status = `Saved ${plural(plan.length, 'row')}.`
      log(sheet, `Saved ${plural(plan.length, 'row')}${done.in_transaction ? ', not committed yet' : ''}.`, plan.map(s => `${s.sql};`).join(' '))
    } catch (error) {
      sheet.status = 'Nothing was saved.'
      log(sheet, String(error), '', true)
      sheet.transaction = await api.inTransaction(sheet.session!).catch(() => false)
      void failure('Nothing was saved', error)
    }
    if (open) log(sheet, `The table keeps its ${plural(rows.length, 'row')}. Run the query again to see more of them.`)
  })
  if (!shown(target, sheet)) return
  drawMessages()
  if (tab === 'result') setView({})
}

/** After the end of a transaction: the table shows again what the database has. */
function settle(sheet: Sheet, undone: boolean) {
  const { before, rows } = sheet
  if (undone && before) {
    for (const [row, old] of before.old) old.forEach((value, i) => { row[i] = value })
    rows.length = 0
    for (const row of before.rows) rows.push(row)
    // Changes of rows that are gone again
    const left = new Set(rows)
    for (const row of [...sheet.edits.changes.keys(), ...sheet.edits.removed]) {
      if (!left.has(row) && !sheet.edits.added.includes(row)) { sheet.edits.changes.delete(row); sheet.edits.removed.delete(row) }
    }
  }
  sheet.before = null
}

/** Asks before changes in the table are lost. */
async function mayLose(sheets: Sheet[], what: string, action: string): Promise<boolean> {
  grid.finishEdit()
  const all = sheets.reduce((sum, sheet) => sum + count(sheet.edits).all, 0)
  return !all || confirm('Changes are not saved', `${plural(all, 'change')} in the table ${all === 1 ? 'is' : 'are'} not saved. ${what}`, action)
}

async function copyText(text: string) {
  try { await navigator.clipboard.writeText(text) } catch (error) { await failure('Cannot copy', error) }
}

/** The table a simple query reads from, for INSERT statements. */
function sourceTable(sql: string, kind: Kind): string[] {
  const { tables, local } = namesAt(sql, 0, kind)
  return tables.length === 1 && !local.length ? tables[0].path : []
}

function cellMenu(e: MouseEvent, column: number, row: Row | null) {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet) return
  const { view, columns } = sheet
  const sorting: Entry[] = [
    ['Sort rising', () => setView({ sort: { column, down: false } })], ['Sort falling', () => setView({ sort: { column, down: true } })],
    ...(view.sort ? [['Do not sort', () => setView({ sort: null })] as Entry] : []),
  ]
  if (!row) return openMenu(e, [...sorting, null, ['Copy name', () => void copyText(columns[column].name)]])
  const cells = grid.selection()
  const chosen = grid.selectedRows()
  const cellValue = value(sheet, row, column)
  const only = (not: boolean) => setView({ only: addOnly(view.only, { column, value: row[column], not }) })
  const plain = (value: string | null) => { const text = value ?? ''; return /[\t\n\r"]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text }
  const single = cells.rows.length === 1 && cells.columns.length === 1
  const lines = (rows: Row[]) => single && rows === cells.rows ? cellValue ?? '' : rows.map(r => r.map(plain).join('\t')).join('\r\n')
  const kind = target.connection.target.kind
  const copyInserts = () => {
    try { void copyText(inserts(sourceTable(sheet.source, kind), cells.columns, cells.rows, kind)) }
    catch (error) { void failure('Cannot copy as INSERT', error instanceof Error ? error.message : error) }
  }
  openMenu(e, [
    ['Copy', () => void copyText(lines(cells.rows))],
    ['Copy with names', () => void copyText(`${cells.columns.map(c => plain(c.name)).join('\t')}\r\n${cells.rows.map(r => r.map(plain).join('\t')).join('\r\n')}`)],
    ['Copy as INSERT', copyInserts],
    null, ['Only rows with this value', () => only(false)], ['Without this value', () => only(true)],
    null, ['Edit value', () => void openValue(row, column)], ['Edit in a window', () => void openValue(row, column, true)], ['Set to NULL', () => void setNull(row, column)],
    ...(sheet.edits.changes.get(row)?.has(column) ? [['Undo this change', () => { forget(sheet.edits, row, column); setView({}) }] as Entry] : []),
    null, ['Add row', () => void addRow()], ['Duplicate row', () => void addRow(row)],
    [chosen.length > 0 && chosen.every(r => sheet.edits.removed.has(r)) ? 'Do not delete' : chosen.length > 1 ? `Delete ${number(chosen.length)} rows` : 'Delete row', () => void deleteRows(chosen)],
    null, ...sorting, null, ['Show value', () => grid.showValue(columns[column].name, cellValue)],
  ])
}

const LOAD_MOST = 200_000

/** Sorting and filtering know only the loaded rows. */
async function loadAll() {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet?.more || sheet.busy || sheet.loading || sheet.session === null) return
  const { rows, session } = sheet
  await whileBusy(target, sheet, 'Loading rows', async () => {
    const end = rows.length + LOAD_MOST
    try {
      while (sheet.more && !sheet.stop && rows.length < end) {
        const answer = await api.more(session!)
        for (const row of answer.rows) rows.push(row)
        sheet.more = answer.more
        sheet.transaction = answer.in_transaction ?? sheet.transaction
      }
      sheet.status = `${sheet.more ? 'First ' : ''}${plural(rows.length, 'row')}.`
    } catch (error) {
      sheet.more = false
      sheet.status = `First ${plural(rows.length, 'row')}, then ${sheet.stop ? 'stopped' : 'an error'}.`
      if (!sheet.stop) log(sheet, String(error), '', true)
    }
    // Cancel has closed the query on the server
    if (sheet.stop && sheet.more) { sheet.more = false; sheet.status = `First ${plural(rows.length, 'row')}, then stopped.` }
  })
  if (shown(target, sheet) && sheet.rows === rows) { grid.added(); drawView(); drawMessages() }
}

function drawPlanOf(sheet?: Sheet) {
  const { plan, statement } = sheet?.plan ?? {}
  const kind = desk?.connection.target.kind
  const measures = kind !== 'sqlite'
  drawPlan($('plan'), plan ?? null, statement?.sql ?? '', { measure: statement && measures ? () => void explain(statement, true) : undefined })
}

function drawMessages() {
  const messages = desk?.sheet.messages ?? []
  $('messages').replaceChildren(...(messages.length ? messages : [el('p', { className: 'empty' }, 'What the database answers appears here.')]))
  $('messages').scrollTop = $('messages').scrollHeight
}

function showTab(next: Tab) {
  tab = next
  if (desk) desk.sheet.tab = next
  for (const button of document.querySelectorAll<HTMLElement>('#tabs [role=tab]')) {
    button.setAttribute('aria-selected', String(button.dataset.tab === tab))
    $(button.dataset.tab!).hidden = button.dataset.tab !== tab
  }
  if (tab === 'history') void loadHistory()
  if (tab === 'result' && desk?.sheet.columns.length) grid.show(desk.sheet.columns, desk.sheet.rows, desk.sheet.view, desk.sheet.edits, true)
  drawView()
}

function log(sheet: Sheet, text: string, sql = '', bad = false) {
  const clock = new Date().toLocaleTimeString('en-GB')
  sheet.messages.push(el('div', { className: bad ? 'entry bad' : 'entry' }, el('time', {}, clock),
    el('div', {}, ...(sql ? [el('code', {}, short(sql))] : []), el('p', {}, text))))
  if (sheet.messages.length > 500) sheet.messages.shift()
}

// ---- Connections

async function reload() {
  connections = await api.connections()
  tree.show(connections)
}

function activate(next: Desk | null) {
  if (next !== desk || !next) {
    save()
    desk = next
    editor.catalog = next && catalogOf(next)
    editor.view.setState(next?.sheet.editor ?? editor.create('', 'postgres'))
    drawResult()
    showTab(next?.sheet.tab ?? 'result')
  }
  draw()
  tree.show(connections)
}

const connecting = new Set<number>()

async function connect(connection: Connection) {
  // A double click on the button asks twice
  if (connecting.has(connection.id) || desks.has(connection.id)) return
  connecting.add(connection.id)
  $('status').textContent = `Connecting to ${connection.name}…`
  try {
    let opened = await api.open(connection.id, null)
    if (opened.result === 'needs-password') {
      const given = await askPassword(connection)
      if (!given) return draw()
      $('status').textContent = `Connecting to ${connection.name}…`
      opened = await api.open(connection.id, given.password)
      if (given.save) await api.saveConnection(connection, given.password)
    }
    if (opened.result !== 'session') return
    const next: Desk = {
      connection, session: opened.session, server: opened.server, schemas: [], schema: null, catalogs: new Map(), ...restoreSheets(connection),
    }
    log(next.sheet, `Connected to ${opened.server}.`)
    desks.set(connection.id, next)
    tree.openConnection(connection.id)
    activate(next)
    editor.view.focus()
    ;[next.schemas, next.schema] = await api.schemas(next.session)
    draw()
    // Ahead of the first completion
    void editor.catalog?.tables().catch(() => {})
  } catch (error) {
    draw()
    await failure(`Cannot connect to ${connection.name}`, error)
  } finally {
    connecting.delete(connection.id)
  }
}

async function failure(title: string, error: unknown) {
  await dialog(title, close => [el('pre', { className: 'value' }, String(error)),
    el('footer', {}, el('button', { type: 'button', onclick: () => close() }, 'Close'))])
}

async function disconnect(connection: Connection) {
  const old = desks.get(connection.id)
  if (!old) return
  const open = old.sheets.filter(s => s.transaction).map(s => s.title)
  if (open.length && !await confirm('Uncommitted changes', `${connection.name} has transactions that are not committed: ${open.join(', ')}. Disconnecting discards their changes.`, 'Discard and disconnect')) return
  if (!await mayLose(old.sheets, 'Disconnecting discards them.', 'Discard and disconnect')) return
  if (desk === old) save()
  for (const sheet of old.sheets) sheet.stop = true
  await api.close(old.session)
  desks.delete(connection.id)
  tree.forget(connection.id)
  if (desk === old) { desk = null; activate([...desks.values()].at(-1) ?? null) }
  else tree.show(connections)
}

async function edit(connection: Connection | null) {
  const folders = [...new Set(connections.map(c => c.folder).filter(Boolean))]
  if (await editConnection(connection, folders) !== undefined) await reload()
}

async function remove(connection: Connection) {
  if (!await confirm('Delete connection', `Delete ${connection.name} with its saved password and the texts in its tabs? The database itself stays as it is.`, 'Delete')) return
  await api.deleteConnection(connection.id)
  localStorage.removeItem(storeKey(connection.id))
  localStorage.removeItem(`draft-${connection.id}`)
  hide(connection.id, [])
  await reload()
}

// ---- Running

/** The selected statements, or all. Positions are those of the whole text. */
async function statementsIn(target: Desk, wholeIfEmpty: boolean): Promise<Statement[]> {
  const { from, to, empty } = editor.selection
  const kind = target.connection.target.kind
  if (!empty) return (await api.split(editor.text.slice(from, to), kind)).map(s => ({ ...s, start: s.start + from, end: s.end + from }))
  const statements = await api.split(editor.text, kind)
  if (wholeIfEmpty) return statements
  // The semicolon still belongs to the statement before it
  const found = statements.find(s => s.start <= from && from <= s.end + 1) ?? statements.findLast(s => s.end < from) ?? statements[0]
  return found ? [found] : []
}

async function runCursor() {
  if (!desk || desk.sheet.busy || desk.sheet.page) return
  const [target, sheet] = [desk, desk.sheet]
  await runAll(target, sheet, await statementsIn(target, false))
}

async function runScript() {
  if (!desk || desk.sheet.busy || desk.sheet.page) return
  const [target, sheet] = [desk, desk.sheet]
  await runAll(target, sheet, await api.split(editor.text, target.connection.target.kind))
}

function describe(answer: Answer): string {
  if (answer.columns.length) return `${answer.more ? 'First ' : ''}${plural(answer.rows.length, 'row')} in ${time(answer.ms)}.`
  if (answer.affected !== null) return `${plural(answer.affected, 'row')} changed in ${time(answer.ms)}.`
  return `Done in ${time(answer.ms)}.`
}

const shown = (target: Desk, sheet: Sheet) => target === desk && sheet === target.sheet

/** Marks a tab as busy and shows for how long. */
async function whileBusy(target: Desk, sheet: Sheet, word: string, work: () => Promise<void>) {
  sheet.busy = true
  sheet.stop = false
  const started = performance.now()
  sheet.status = `${word}…`
  draw()
  const clock = setInterval(() => {
    // Only on the screen: the status of the tab may be the result already
    if (shown(target, sheet)) $('status').textContent = `${sheet.transaction ? 'Uncommitted changes. ' : ''}${word} for ${time(Math.round(performance.now() - started))}…`
  }, 250)
  try { await work() } finally {
    clearInterval(clock)
    sheet.busy = false
    draw()
  }
}

/** Only these certainly leave the table as it is. */
const mayReturnRows = (sql: string) => !/^\s*(insert|update|delete|merge|commit|rollback|begin|start|create|alter|drop|truncate|set)\b/i.test(sql) || /\breturning\b/i.test(sql)

async function runAll(target: Desk, sheet: Sheet, statements: Statement[], inEditor = true) {
  if (sheet.busy || !statements.length) return
  editor.closeSuggestions()
  if (statements.some(s => mayReturnRows(s.sql)) && !await mayLose([sheet], 'A new result replaces them.', 'Discard and run') || sheet.busy) return
  const { connection } = target
  if (!connection.target.read_only) {
    const risky = statements.filter(s => s.risk === 'all-rows' || s.risk === 'structure' && connection.production)
    if (risky.length && !await confirmRisks(connection, risky)) return
    if (sheet.busy) return
  }
  let next: Tab = 'messages'
  let failed: Statement | null = null
  let changed = false
  await whileBusy(target, sheet, 'Running', async () => {
    for (const statement of statements) {
      if (sheet.stop) {
        sheet.status = 'Stopped.'
        log(sheet, 'Stopped before this statement.', statement.sql, true)
        next = 'messages'
        break
      }
      try {
        sheet.session ??= await api.openTab(target.session, sheet.schema)
        const answer = await api.run(sheet.session, statement.sql, settings.page_size)
        const ended = sheet.transaction && answer.in_transaction === false
        sheet.transaction = answer.in_transaction ?? sheet.transaction
        if (ended) settle(sheet, /^\s*(rollback|abort)\b/i.test(statement.sql))
        sheet.status = describe(answer)
        log(sheet, sheet.status, statement.sql)
        if (answer.output.length) log(sheet, answer.output.join('\n'))
        // Printed lines are the only result of a block
        if (answer.output.length && !answer.columns.length) next = 'messages'
        if (answer.columns.length) {
          Object.assign(sheet, { columns: answer.columns, rows: answer.rows, more: answer.more, view: emptyView(), source: statement.sql, edits: emptyEdits(), target: null, before: null })
          next = 'result'
        } else {
          sheet.more = false
          // Neither rows nor a count: possibly a CREATE or DROP, which the tree should show
          changed ||= answer.affected === null
        }
      } catch (error) {
        sheet.more = false
        sheet.status = 'Failed.'
        log(sheet, String(error), statement.sql, true)
        next = 'messages'
        failed = statement
        // An error may have ended the transaction, or left it open
        sheet.transaction = sheet.session !== null && await api.inTransaction(sheet.session).catch(() => false)
        break
      }
    }
  })
  sheet.tab = next
  if (changed) refresh(target)
  if (!shown(target, sheet)) return
  drawResult()
  showTab(next)
  if (failed && inEditor && statements.length > 1) editor.select((failed as Statement).start, (failed as Statement).end)
}

async function explainCursor() {
  if (!desk || desk.sheet.busy || desk.sheet.page) return
  const [statement] = await statementsIn(desk, false)
  if (statement) await explain(statement, false)
}

/** `measure` runs the statement; the server undoes its changes afterwards. */
async function explain(statement: Statement, measure: boolean) {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet || sheet.busy) return
  editor.closeSuggestions()
  if (measure && !statement.reads && !target.connection.target.read_only) {
    const where = target.connection.production ? `${target.connection.name} is a production database. ` : ''
    if (!await confirm('Measure a change', `${where}Measuring runs the statement and its triggers, then rolls the changes back. Until then it holds its locks, and used numbers of sequences stay used.`, 'Run and roll back')) return
    if (sheet.busy) return
  }
  const open = sheet.more
  sheet.more = false
  await whileBusy(target, sheet, measure ? 'Measuring' : 'Planning', async () => {
    try {
      sheet.session ??= await api.openTab(target.session, sheet.schema)
      sheet.plan = { plan: await api.plan(sheet.session, statement.sql, measure), statement }
      sheet.status = measure ? 'Measured.' : 'Planned.'
      sheet.tab = 'plan'
    } catch (error) {
      sheet.status = 'Failed.'
      log(sheet, String(error), statement.sql, true)
      sheet.tab = 'messages'
    }
    if (open) log(sheet, `The table keeps its ${plural(sheet.rows.length, 'row')}. Run the query again to see more of them.`)
    if (sheet.session !== null) sheet.transaction = await api.inTransaction(sheet.session).catch(() => false)
  })
  if (!shown(target, sheet)) return
  drawMessages()
  drawPlanOf(sheet)
  showTab(sheet.tab)
}

/** After changes to the structure. */
function refresh(target: Desk) {
  tree.changed()
  target.catalogs.clear()
  tree.show(connections)
}

async function loadMore() {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet?.more || sheet.loading || sheet.busy || sheet.session === null) return
  sheet.loading = true
  const rows = sheet.rows
  try {
    const answer = await api.more(sheet.session)
    if (sheet.rows !== rows) return
    for (const row of answer.rows) rows.push(row)
    sheet.more = answer.more
    sheet.transaction = answer.in_transaction ?? sheet.transaction
    sheet.status = `${sheet.more ? 'First ' : ''}${plural(rows.length, 'row')}.`
  } catch (error) {
    if (sheet.rows !== rows) return
    sheet.more = false
    sheet.status = `First ${plural(rows.length, 'row')}, then an error.`
    log(sheet, String(error), '', true)
  } finally {
    sheet.loading = false
  }
  if (shown(target, sheet)) { draw(); grid.added() }
}

async function cancel() {
  const sheet = desk?.sheet
  if (!sheet?.busy) return
  sheet.stop = true
  if (sheet.session !== null) await api.cancel(sheet.session).catch(error => failure('Cannot cancel', error))
}

async function finish(how: 'commit' | 'rollback') {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet || sheet.busy || !sheet.transaction || sheet.session === null) return
  sheet.more = false
  try {
    sheet.transaction = await api[how](sheet.session)
    settle(sheet, how === 'rollback')
    if (shown(target, sheet) && tab === 'result') setView({})
    sheet.status = how === 'commit' ? 'Committed.' : 'Rolled back.'
    log(sheet, sheet.status)
    refresh(target)
  } catch (error) {
    sheet.status = 'Failed.'
    log(sheet, String(error), '', true)
    if (shown(target, sheet)) showTab('messages')
  }
  draw()
  if (shown(target, sheet)) drawMessages()
}

async function useSchema(name: string) {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet) return
  try {
    if (sheet.session !== null) {
      await api.useSchema(sheet.session, name)
      sheet.more = false
    }
    sheet.schema = name
    sheet.status = `Schema ${name}.`
    tree.show(connections)
    void editor.catalog?.tables().catch(() => {})
  } catch (error) { await failure('Cannot change the schema', error) }
  draw()
}

async function exportResult() {
  const target = desk
  const sheet = desk?.sheet
  if (!target || !sheet?.columns.length || sheet.busy || sheet.loading || sheet.session === null) return
  const { columns, rows } = sheet
  const text = sheet.more ? `All rows of the query go into the file, also those after the ${plural(rows.length, 'row')} you see.` : `${plural(rows.length, 'row')} go into the file.`
  const unsaved = count(sheet.edits).all ? ' Changes that are not saved are not in it.' : ''
  const all = isActive(sheet.view) ? `${text} The sort and filter of the table do not apply to it.` : text
  const choice = await askExport(target.connection.name.replace(/[\\/:*?"<>|]/g, '_'), all + unsaved)
  if (!choice) return
  if (sheet.busy || sheet.rows !== rows) return failure('Nothing was exported', 'The result has changed in the meantime. Export it again.')
  const more = sheet.more
  // The export reads the open query to its end, so the table cannot go on reading
  sheet.more = false
  await whileBusy(target, sheet, 'Exporting', async () => {
    try {
      const done = await api.export(sheet.session!, choice.path, choice.format, columns, rows, more)
      sheet.status = `Exported ${plural(done.rows, 'row')}.`
      log(sheet, `Exported ${plural(done.rows, 'row')} to ${choice.path}.${done.shortened ? ` ${plural(done.shortened, 'value')} longer than a cell of Excel can be and shortened.` : ''}`)
      if (more) log(sheet, `The table keeps its ${plural(rows.length, 'row')}. Run the query again to see more of them.`)
    } catch (error) {
      sheet.status = 'The export failed.'
      log(sheet, `The export failed, no file was written. ${String(error)}`, '', true)
      sheet.tab = 'messages'
    }
    sheet.transaction = await api.inTransaction(sheet.session!).catch(() => false)
  })
  if (!shown(target, sheet)) return
  drawMessages()
  showTab(sheet.tab)
}

async function formatText() {
  const target = desk
  if (!target || target.sheet.page) return
  const sheet = target.sheet
  const before = editor.view.state.doc
  const { changes, skipped } = await format(await statementsIn(target, true), target.connection.target.kind)
  // Typed or changed tabs in the meantime
  if (!shown(target, sheet) || editor.view.state.doc !== before) return
  if (changes.length) editor.view.dispatch({ changes })
  sheet.status = skipped ? `${plural(skipped, 'statement')} left as before.` : 'Formatted.'
  draw()
  editor.view.focus()
}

// ---- History

async function loadHistory() {
  const select = $<HTMLSelectElement>('history-connection')
  const chosen = select.value
  select.replaceChildren(el('option', { value: '' }, 'All connections'),
    ...[...new Set(connections.map(c => c.name))].map(name => el('option', { value: name, selected: name === chosen }, name)))
  const entries = await api.history($<HTMLInputElement>('history-text').value, select.value)
  $('history-list').replaceChildren(...entries.map(entry => el('li', { className: entry.error ? 'entry bad' : 'entry', title: entry.error ?? '' },
    el('time', {}, new Date(entry.at * 1000).toLocaleString('sv-SE')),
    el('div', {}, el('code', {}, short(entry.sql)), el('p', {}, `${entry.connection}, ${entry.error ? 'failed after ' : ''}${time(entry.ms)}`)),
    el('button', { type: 'button', title: 'Adds the statement at the end of the editor', onclick: () => { workSheet(); editor.append(`${entry.sql};`) } }, 'Insert'))))
  if (!entries.length) $('history-list').append(el('li', { className: 'empty' }, 'No statements found.'))
}

// ---- Settings and layout

function apply(next: Settings) {
  settings = next
  document.documentElement.dataset.theme = next.theme
  document.documentElement.style.setProperty('--editor-size', `${next.font_size}px`)
  if (next.font) document.documentElement.style.setProperty('--mono', `${JSON.stringify(next.font)}, "Cascadia Mono", Consolas, monospace`)
  else document.documentElement.style.removeProperty('--mono')
  for (const node of document.querySelectorAll<HTMLElement>('[data-keys]')) {
    node.dataset.title ??= node.title
    node.title = withKeysOf(node.dataset.title, node.dataset.keys as Action)
  }
  editor.runKeys = keysOf('run', next.keys)
  // The editor shows the keys too, and measures its letters anew
  editor.view.setState(editor.view.state)
  editor.view.requestMeasure()
}

/** A hint with the keys of an action behind it. */
function withKeysOf(text: string, action: Action): string {
  const chord = keysOf(action, settings.keys)
  return chord ? `${text} (${chord})` : text
}

function splitter(id: string, variable: string, value: (e: PointerEvent) => number) {
  const set = (size: number) => document.documentElement.style.setProperty(variable, `${size}px`)
  const saved = localStorage.getItem(variable)
  if (saved) set(Number(saved))
  $(id).addEventListener('pointerdown', e => {
    $(id).setPointerCapture(e.pointerId)
    const move = (e: PointerEvent) => { const size = Math.round(value(e)); set(size); localStorage.setItem(variable, String(size)) }
    $(id).addEventListener('pointermove', move)
    $(id).addEventListener('lostpointercapture', () => $(id).removeEventListener('pointermove', move), { once: true })
  })
}

// The frame, the margin of the card and half of the splitter
const EDGE = 17
splitter('split-x', '--side', e => Math.min(Math.max(e.clientX - EDGE, 200), innerWidth - 460))
splitter('split-y', '--panel', e => Math.min(Math.max(innerHeight - e.clientY - EDGE, 100), innerHeight - 220))

function showSide(show: boolean) {
  const inSide = $('side').contains(document.activeElement)
  document.body.classList.toggle('no-side', !show)
  $('side-show').hidden = show
  localStorage.setItem('side', show ? 'shown' : 'hidden')
  if (inSide && !show) $('side-show').focus()
}

drawIcons()
const treeSearch = $<HTMLInputElement>('tree-search')
let typing = 0
const later = (work: () => void) => { clearTimeout(typing); typing = setTimeout(work, 180) }
const searchTree = () => { $('tree-title').textContent = treeSearch.value.trim() ? 'Found' : 'Connections'; tree.search(treeSearch.value) }
treeSearch.addEventListener('input', () => later(searchTree))
treeSearch.addEventListener('keydown', e => {
  if (e.key === 'Escape') { treeSearch.value = ''; searchTree() }
  else if (e.key === 'ArrowDown') $('tree').querySelector<HTMLElement>('.line')?.focus()
  else return
  e.preventDefault()
})
$('side-sessions').addEventListener('click', () => openSessions())
$('side-compare').addEventListener('click', () => openCompare())
$('side-update').addEventListener('click', () => void offerUpdate(mayClose))
$('side-snippets').addEventListener('click', () => void openSnippets())
$('side-history').addEventListener('click', () => { workSheet(); showTab('history'); $('history-text').focus() })
$('add-row').addEventListener('click', () => void addRow())
const filter = $<HTMLInputElement>('filter')
filter.addEventListener('input', () => later(() => setView({ text: filter.value })))
filter.addEventListener('keydown', e => { if (e.key === 'Escape') { filter.value = ''; setView({ text: '' }) } })
showSide(localStorage.getItem('side') !== 'hidden')
$('side-hide').addEventListener('click', () => showSide(false))
$('side-show').addEventListener('click', () => { showSide(true); $('side-hide').focus() })

$('run').addEventListener('click', () => void runCursor())
$('run-all').addEventListener('click', () => void runScript())
$('explain').addEventListener('click', () => void explainCursor())
$('cancel').addEventListener('click', () => void cancel())
$('commit').addEventListener('click', () => void finish('commit'))
$('rollback').addEventListener('click', () => void finish('rollback'))
$('add').addEventListener('click', () => void edit(null))
$('export').addEventListener('click', () => void exportResult())
$('format').addEventListener('click', () => void formatText())
$('schema').addEventListener('change', e => void useSchema((e.target as HTMLSelectElement).value))
$('settings').addEventListener('click', async () => { const next = await editSettings(settings); if (next) { apply(next); draw() } })
$('tabs').addEventListener('click', e => { const next = (e.target as HTMLElement).dataset.tab; if (next) showTab(next as Tab) })
$('history-search').addEventListener('submit', e => e.preventDefault())
$('history-text').addEventListener('input', () => void loadHistory())
$('history-connection').addEventListener('change', () => void loadHistory())
$('history-clear').addEventListener('click', async () => {
  if (!await confirm('Clear history', 'Delete all remembered statements of all connections?', 'Clear history')) return
  await api.clearHistory()
  await loadHistory()
})
const turn = (by: number) => { if (desk) showSheet(desk.sheets.at((desk.sheets.indexOf(desk.sheet) + by) % desk.sheets.length)!) }
const acts: Record<Action, () => void> = {
  'run': () => void runCursor(),
  'run-all': () => void runScript(),
  'explain': () => void explainCursor(),
  'cancel': () => void cancel(),
  'format': () => void formatText(),
  'search': () => { showSide(true); treeSearch.select() },
  'filter': () => { if (desk?.sheet.columns.length) { showTab('result'); filter.select() } },
  'sidebar': () => showSide(document.body.classList.contains('no-side')),
  'new-tab': () => { addSheet() },
  'close-tab': () => { if (desk) void closeSheet(desk.sheet) },
  'reopen-tab': () => { reopenSheet() },
  'next-tab': () => turn(1),
  'previous-tab': () => turn(-1),
}
// Before the editor, which has its own meaning for some of these keys
addEventListener('keydown', e => {
  // AltGr writes signs
  const chord = e.getModifierState('AltGraph') ? undefined : chordOf(e)
  if (document.querySelector('dialog')) { if (reloads(chord)) e.preventDefault(); return }
  const action = actionOf(chord, settings.keys)
  if (action) acts[action]()
  // Would mark the texts of the whole window; the table marks its cells by itself
  else if (chord === 'Ctrl+A' && !(e.target as HTMLElement).closest('input, .cm-editor, #result')) {}
  else if (!reloads(chord)) return
  e.preventDefault()
  e.stopPropagation()
}, true)
addEventListener('contextmenu', e => { if (!(e.target as HTMLElement).closest('input, .cm-editor, pre')) e.preventDefault() })

// ---- The window has no title bar of the system

const appWindow = getCurrentWindow()
async function drawMaximize() {
  const max = await appWindow.isMaximized()
  const button = $('win-max')
  button.replaceChildren(icon(max ? 'restore' : 'maximize'))
  button.title = max ? 'Restore' : 'Maximize'
  button.setAttribute('aria-label', button.title)
}
$('win-min').addEventListener('click', () => void appWindow.minimize())
$('win-max').addEventListener('click', () => void appWindow.toggleMaximize())
$('win-close').addEventListener('click', () => void appWindow.close())
void appWindow.onResized(() => void drawMaximize())
void drawMaximize()
// A dialog lies over the bar, but the window can still be moved there
addEventListener('mousedown', e => {
  if (e.button !== 0 || !(e.target instanceof HTMLDialogElement) || e.clientY > 48) return
  const box = e.target.getBoundingClientRect()
  if (e.clientY < box.top || e.clientX < box.left || e.clientX > box.right) void appWindow.startDragging()
})

/** Asks about everything that gets lost when Ferrit closes. */
async function mayClose(): Promise<boolean> {
  save()
  const open = [...desks.values()].filter(d => d.sheets.some(s => s.transaction)).map(d => d.connection.name)
  if (open.length && !await confirm('Uncommitted changes', `Not committed yet: ${open.join(', ')}. Closing Ferrit discards these changes.`, 'Discard and close')) return false
  return mayLose([...desks.values()].flatMap(d => d.sheets), 'Closing Ferrit discards them.', 'Discard and close')
}

void getCurrentWindow().onCloseRequested(async e => { if (!await mayClose()) e.preventDefault() })

async function openSnippets() {
  const selected = desk && !desk.sheet.page ? editor.text.slice(editor.selection.from, editor.selection.to) : ''
  const text = await editSnippets(selected, desk !== null, list => { editor.snippets = list })
  if (text === undefined || !desk) return
  workSheet()
  editor.insertSnippet(text)
}

apply(await api.settings())
editor.snippets = await api.snippets()
showTab('result')
drawResult()
draw()
await reload()
lookNowAndThen(() => settings.check_updates)
