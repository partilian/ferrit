import { type Connection, type DbObject, type ObjectKind, type Routine, api } from './api'
import { call } from './calls'
import { el } from './dom'
import { type Entry, openMenu } from './menu'
import { KIND_ICONS, type IconName, icon } from './icons'

const GROUPS: [ObjectKind, string][] = [
  ['table', 'Tables'], ['view', 'Views'], ['index', 'Indexes'], ['sequence', 'Sequences'],
  ['procedure', 'Procedures'], ['function', 'Functions'], ['package', 'Packages'],
]

/** More would only be noise; the next letter makes them fewer. */
const MOST_FOUND = 200

interface Item {
  label: string
  note?: string
  className?: string
  color?: string
  icon?: IconName
  /** Remembers over a redraw that the item is open. */
  key: string
  children?: () => Promise<Item[]>
  open?: boolean
  /** Double click or Enter. */
  act?: () => void
  /** A click on the item instead of opening it. */
  pick?: () => void
  buttons?: [string, string, () => void][]
  /** Always visible, unlike the buttons. */
  badge?: HTMLButtonElement
  /** For the right mouse button; without it the menu has the buttons. */
  menu?: Entry[]
  /** Further entries behind those of the buttons. */
  more?: Entry[]
}

export interface TreeActions {
  session(id: number): number | undefined
  active(): number | undefined
  /** The schema chosen for the work, which the tree's own connection does not know. */
  schema(id: number): string | null | undefined
  /** Those of the schemas the user wants to see. */
  visible(id: number, names: string[]): string[]
  chooseSchemas(connection: Connection): void
  hideSchema(connection: Connection, name: string): void
  connect(connection: Connection): void
  activate(connection: Connection): void
  disconnect(connection: Connection): void
  refresh(connection: Connection): void
  sessions(connection: Connection): void
  compare(connection: Connection, schema: string | null): void
  copy(text: string): void
  /** Writes a name into the editor. */
  insert(connection: Connection, path: string[]): void
  edit(connection: Connection): void
  remove(connection: Connection): void
  /** Opens a text in a new tab. */
  open(connection: Connection, title: string, text: () => Promise<string>): void
  firstRows(connection: Connection, schema: string, table: string): void
}

export class Tree {
  private opened = new Set<string>()
  private connections: Connection[] = []
  private selected = ''
  private query = ''
  /** The objects of a schema for the search, until something changes. */
  private found = new Map<string, Promise<DbObject[]>>()

  constructor(private box: HTMLElement, private actions: TreeActions) {
    box.addEventListener('keydown', e => this.key(e))
    box.addEventListener('focusin', e => this.select(e.target as HTMLElement))
  }

  /** Forgets what was open below a connection. */
  forget(id: number) {
    for (const key of this.opened) if (key.startsWith(`c${id}/`)) this.opened.delete(key)
  }

  private select(line: HTMLElement) {
    if (!line.classList.contains('line')) return
    for (const old of this.box.querySelectorAll('.selected')) old.classList.remove('selected')
    this.selected = line.classList.contains('object') ? line.dataset.key ?? '' : ''
    if (this.selected) line.classList.add('selected')
  }

  /** Forgets what was read for the search. */
  changed() { this.found.clear() }

  search(text: string) {
    this.query = text.trim().toLowerCase()
    this.show(this.connections)
  }

  /** What matches in the shown schemas of a connection, the best first. */
  private async matches(c: Connection, session: number): Promise<Item[]> {
    const query = this.query
    const [all] = await api.schemas(session)
    const list: { schema: string; object: DbObject; at: number }[] = []
    for (const schema of all.length ? this.actions.visible(c.id, all) : ['']) {
      if (query !== this.query) return []
      const key = `${session}/${schema}`
      let objects = this.found.get(key)
      if (!objects) {
        objects = api.objects(session, schema)
        this.found.set(key, objects)
        objects.catch(() => this.found.delete(key))
      }
      // One schema that cannot be read must not hide what the others have
      for (const object of await objects.catch(() => [])) {
        const at = object.name.toLowerCase().indexOf(query)
        if (at >= 0) list.push({ schema, object, at })
      }
    }
    list.sort((a, b) => Number(a.at > 0) - Number(b.at > 0) || a.object.name.length - b.object.name.length || a.object.name.localeCompare(b.object.name))
    const items = list.slice(0, MOST_FOUND).map(({ schema, object }) => ({ ...this.object(c, session, schema, object), note: schema || undefined }))
    if (list.length > MOST_FOUND) items.push({ label: `${list.length - MOST_FOUND} more, type further letters`, key: '', className: 'column', note: undefined })
    return items
  }

  openConnection(id: number) { this.opened.add(`c${id}/`) }

  show(connections: Connection[]) {
    this.connections = connections
    if (this.query) return this.showFound()
    const folders = Map.groupBy(connections, c => c.folder)
    const items = [...folders].flatMap(([folder, list]): Item[] => {
      const children = list.map(c => this.connection(c))
      return folder ? [{ label: folder, className: 'folder', icon: 'folder', key: `f${folder}`, open: true, children: async () => children }] : children
    })
    const top = this.box.scrollTop
    this.box.replaceChildren(...items.map(item => this.node(item, 0)))
    this.box.scrollTop = top
    if (!connections.length) this.box.append(el('p', { className: 'empty' }, 'Add a connection to begin.'))
  }

  private showFound() {
    const open = this.connections.filter(c => this.actions.session(c.id) !== undefined)
    const named = this.connections.filter(c => !open.includes(c) && c.name.toLowerCase().includes(this.query))
    const items = [
      ...open.map((c): Item => ({ ...this.connection(c), key: '', open: true, badge: undefined, children: () => this.matches(c, this.actions.session(c.id)!) })),
      ...named.map(c => this.connection(c)),
    ]
    this.box.replaceChildren(...items.map(item => this.node(item, 0)))
    if (!open.length) this.box.append(el('p', { className: 'empty' }, 'Tables are searched in open connections. Connect first.'))
  }

  private connection(c: Connection): Item {
    const session = this.actions.session(c.id)
    const connected = session !== undefined
    // Its text comes with the schemas
    const badge = el('button', { type: 'button', className: 'badge', hidden: true, title: 'Choose which schemas are shown',
      onclick: (e: Event) => { e.stopPropagation(); this.actions.chooseSchemas(c) } })
    return {
      label: c.name, key: `c${c.id}/`, color: c.color, icon: 'database', note: [c.production && 'production', c.target.read_only && 'read-only'].filter(Boolean).join(', ') || undefined,
      className: `connection${c.production ? ' production' : ''}${connected ? ' connected' : ''}${this.actions.active() === c.id ? ' active' : ''}`,
      children: connected ? () => this.schemas(c, session, badge) : undefined,
      badge: connected ? badge : undefined,
      more: connected ? [null, ...(c.target.kind === 'sqlite' ? [] : [['Sessions', () => this.actions.sessions(c)] as Entry]), ['Compare schemas', () => this.actions.compare(c, null)]] : undefined,
      act: connected ? undefined : () => this.actions.connect(c),
      pick: connected ? () => this.actions.activate(c) : undefined,
      buttons: connected
        ? [['Refresh', 'Reads the schemas and objects again', () => this.actions.refresh(c)], ['Disconnect', 'Disconnect', () => this.actions.disconnect(c)]]
        : [['Connect', 'Connect', () => this.actions.connect(c)], ['Edit', 'Edit', () => this.actions.edit(c)], ['Delete', 'Delete', () => this.actions.remove(c)]],
    }
  }

  private async schemas(c: Connection, session: number, badge: HTMLButtonElement): Promise<Item[]> {
    const [all, initial] = await api.schemas(session)
    const names = this.actions.visible(c.id, all)
    const current = this.actions.schema(c.id) ?? initial
    if (!all.length) return this.groups(c, session, '')
    badge.textContent = `${names.length} of ${all.length}`
    badge.hidden = false
    // The current schema first, that is where one usually looks
    names.sort((a, b) => Number(b === current) - Number(a === current))
    return names.map(name => ({
      label: name, key: `c${c.id}/${name}/`, className: 'schema', icon: 'schema', note: name === current ? 'current' : undefined,
      children: () => this.groups(c, session, name),
      menu: [
        ...(names.length > 1 ? [['Hide', () => this.actions.hideSchema(c, name)] as Entry] : []),
        ['Choose schemas', () => this.actions.chooseSchemas(c)], ['Compare', () => this.actions.compare(c, name)], ['Refresh', () => this.actions.refresh(c)],
        null, ['Copy name', () => this.actions.copy(name)], ['Insert name', () => this.actions.insert(c, [name])],
      ],
      buttons: names.length > 1 ? [['Hide', 'Hides the schema here; the number at the connection brings it back', () => this.actions.hideSchema(c, name)]] : undefined,
    }))
  }

  private async groups(c: Connection, session: number, schema: string): Promise<Item[]> {
    const groups = Map.groupBy(await api.objects(session, schema), object => object.kind)
    return GROUPS.filter(([kind]) => groups.has(kind)).map(([kind, label]) => {
      const objects = groups.get(kind)!
      return {
        label, note: String(objects.length), className: 'group', icon: KIND_ICONS[kind], key: `c${c.id}/${schema}/${kind}`,
        children: async () => objects.map(object => this.object(c, session, schema, object)),
      }
    })
  }

  private object(c: Connection, session: number, schema: string, object: DbObject): Item {
    const item = this.objectItem(c, session, schema, object)
    // The parameters in the names of PostgreSQL are no part of a name in a statement
    const name = object.kind === 'procedure' || object.kind === 'function' ? object.name.replace(/\(.*$/s, '') : object.name
    const path = [schema, name].filter(Boolean)
    return {
      ...item, icon: KIND_ICONS[object.kind],
      menu: [...item.buttons!.map(([label, , act]): Entry => [label === 'Rows' ? 'Show rows' : label === 'DDL' ? 'Open DDL' : label, act]),
        null, ['Copy name', () => this.actions.copy(name)], ['Insert name', () => this.actions.insert(c, path)]],
    }
  }

  private objectItem(c: Connection, session: number, schema: string, { name, kind }: DbObject): Item {
    const key = `c${c.id}/${schema}/${kind}/${name}`
    const ddl = () => this.actions.open(c, name, () => api.ddl(session, schema, name, kind))
    const buttons: Item['buttons'] = [['DDL', 'Opens the statements that create it in a new tab', ddl]]
    if (kind === 'table' || kind === 'view') {
      const show = () => this.actions.firstRows(c, schema, name)
      buttons.unshift(['Rows', 'Shows the first rows', show])
      return {
        label: name, key, className: 'object', act: show, buttons,
        children: async () => (await api.tableColumns(session, schema, name)).map(column => ({
          label: column.name, className: column.primary_key ? 'column key' : 'column', key: '',
          menu: [['Copy name', () => this.actions.copy(column.name)], ['Insert name', () => this.actions.insert(c, [column.name])]],
          note: `${column.type.toLowerCase()}${column.nullable ? '' : ', not null'}${column.primary_key ? ', key' : ''}`,
        })),
      }
    }
    // PostgreSQL has the parameters in the name already
    const routines = (kind === 'procedure' || kind === 'function' || kind === 'package') && (c.target.kind === 'oracle' || c.target.kind === 'mysql')
    if (!routines) return { label: name, key, className: 'object', act: ddl, buttons }
    const load = () => api.routines(session, schema, name, kind)
    if (kind === 'package') {
      return {
        label: name, key, className: 'object', act: ddl, buttons,
        children: async () => (await load()).map((routine, i) => ({
          label: routine.name, key: `${key}/${i}`, className: 'object', note: routine.returns ? `returns ${routine.returns.toLowerCase()}` : 'procedure',
          children: async () => this.parameters(routine),
          buttons: [['Call', 'Writes a call into a new tab, without running it',
            () => this.actions.open(c, routine.name, async () => call(c.target.kind, [schema, name], routine))]],
        })),
      }
    }
    buttons.unshift(['Call', 'Writes a call into a new tab, without running it', () => this.actions.open(c, name, async () => {
      const [routine] = await load()
      if (!routine) throw new Error(`${name} does not exist any more`)
      return call(c.target.kind, [schema], routine)
    })])
    return { label: name, key, className: 'object', act: ddl, buttons, children: async () => (await load()).flatMap(routine => this.parameters(routine)) }
  }

  private parameters({ parameters, returns }: Routine): Item[] {
    return [...parameters.map(p => ({ label: p.name, className: 'column', key: '', note: [p.type.toLowerCase(), p.direction, p.optional && 'optional'].filter(Boolean).join(', ') })),
      ...(returns ? [{ label: 'returns', className: 'column', key: '', note: returns.toLowerCase() }] : [])]
  }

  private node(item: Item, level: number): HTMLElement {
    const line = el('div', {
      className: `line ${item.className ?? ''}${item.key && item.key === this.selected ? ' selected' : ''}`, 'data-key': item.key, role: 'treeitem', tabIndex: 0, style: `--level:${level}`, title: item.label, ...(item.color ? { 'data-color': item.color } : {}),
    }, el('i', { className: 'arrow' }), ...(item.icon ? [icon(item.icon)] : []),
      el('span', { className: 'label' }, item.label))
    if (item.note) line.append(el('span', { className: 'note' }, item.note))
    if (item.buttons) {
      line.append(el('span', { className: 'buttons' }, ...item.buttons.map(([label, title, act]) =>
        el('button', { type: 'button', title, tabIndex: -1, onclick: (e: Event) => { e.stopPropagation(); act() } }, label))))
    }
    // Last, so that it does not move away when the buttons appear
    if (item.badge) line.append(item.badge)
    const below = el('div', { role: 'group', hidden: true })
    const whole = el('div', {}, line, below)
    const { children, key } = item
    if (children) {
      const set = async (open: boolean) => {
        line.setAttribute('aria-expanded', String(open))
        below.hidden = !open
        if (key) open ? this.opened.add(key) : this.opened.delete(key)
        if (!open || below.childElementCount) return
        below.append(el('p', { className: 'empty' }, 'Loading…'))
        try {
          const items = await children()
          below.replaceChildren(...items.map(item => this.node(item, level + 1)))
          if (!items.length) below.append(el('p', { className: 'empty' }, 'Nothing here.'))
        } catch (error) {
          below.replaceChildren(el('p', { className: 'empty bad' }, String(error)))
        }
      }
      void set(item.open === true || this.opened.has(key))
      line.addEventListener('toggle-item', () => void set(line.getAttribute('aria-expanded') !== 'true'))
    }
    line.addEventListener('click', e => {
      // The second click of a double click must not close what the first one opened
      if (e.detail > 1) return
      const arrow = (e.target as HTMLElement).classList.contains('arrow')
      if (item.pick && !arrow) item.pick()
      else line.dispatchEvent(new Event('toggle-item'))
    })
    line.addEventListener('contextmenu', e => {
      const entries = item.menu ?? [...(item.badge ? [['Choose schemas', () => item.badge!.click()] as Entry] : []), ...(item.buttons ?? []).map(([label, , act]): Entry => [label, act]), ...(item.more ?? [])]
      if (!line.contains(document.activeElement)) line.focus()
      // SQLite has no schemas to choose from
      openMenu(e, item.badge?.hidden ? entries.slice(1) : entries)
    })
    line.addEventListener('dblclick', () => item.act?.())
    line.addEventListener('act-item', () => (item.act ?? item.pick ?? (() => line.dispatchEvent(new Event('toggle-item'))))())
    return whole
  }

  private key(e: KeyboardEvent) {
    const line = e.target as HTMLElement
    if (!line.classList.contains('line')) return
    const lines = [...this.box.querySelectorAll<HTMLElement>('.line')].filter(line => line.checkVisibility())
    const at = lines.indexOf(line)
    const open = line.getAttribute('aria-expanded')
    if (e.key === 'ArrowDown') lines[at + 1]?.focus()
    else if (e.key === 'ArrowUp') lines[at - 1]?.focus()
    else if (e.key === 'ArrowRight' && open === 'false' || e.key === 'ArrowLeft' && open === 'true') line.dispatchEvent(new Event('toggle-item'))
    else if (e.key === 'ArrowLeft') (line.parentElement?.parentElement?.previousElementSibling as HTMLElement | null)?.focus()
    else if (e.key === 'Enter') line.dispatchEvent(new Event('act-item'))
    else return
    e.preventDefault()
  }
}
