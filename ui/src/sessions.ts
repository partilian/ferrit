import { type Activity, type Connection, type Peer, api } from './api'
import { arrange } from './arrange'
import { confirm, el } from './dom'
import { type Entry, openMenu } from './menu'

export interface Page { node: HTMLElement; shown(): void; hidden(): void; /** The tab is gone for good. */ closed?(): void }

const EVERY = 5000
const time = (seconds: number | null) => {
  if (seconds === null) return ''
  const s = Math.max(0, Math.round(seconds))
  return s < 60 ? `${s} s` : s < 3600 ? `${Math.floor(s / 60)} min ${s % 60} s` : s < 86400 ? `${Math.floor(s / 3600)} h ${Math.floor(s % 3600 / 60)} min` : `${Math.floor(s / 86400)} d ${Math.floor(s % 86400 / 3600)} h`
}

/** The sessions of a server, who waits for whom, and a way to stop them. */
export function sessionsPage(connection: Connection, session: number, actions: { copy(text: string): void; open(text: string): void }): Page {
  let activity: Activity = { sessions: [], note: null }
  let which: 'all' | 'active' | 'waiting' = 'all'
  let timer = 0
  let loading = false
  let visible = false
  let pressed = false
  const open = new Set<string>()
  const readOnly = connection.target.read_only

  const body = el('tbody')
  const status = el('span', { role: 'status' })
  const note = el('p', { className: 'page-note', hidden: true })
  const auto = el('input', { type: 'checkbox', checked: true })
  const segments = ([['all', 'All'], ['active', 'Active'], ['waiting', 'Waiting']] as const).map(([id, label]) =>
    el('button', { type: 'button', role: 'tab', 'aria-selected': String(id === which), onclick: () => { which = id; segments.forEach((s, i) => s.setAttribute('aria-selected', String(['all', 'active', 'waiting'][i] === id))); draw() } }, label))
  const node = el('section', { className: 'page sessions', 'aria-label': 'Sessions' },
    el('header', {}, el('h2', {}, 'Sessions'), el('div', { className: 'segments', role: 'tablist', 'aria-label': 'Which sessions' }, ...segments),
      status, el('span', { className: 'gap' }), el('label', { className: 'check' }, auto, 'Every 5 seconds'),
      el('button', { type: 'button', onclick: () => void load() }, 'Refresh')),
    note,
    el('div', { className: 'page-body' }, el('table', { className: 'list' }, el('thead', {}, el('tr', {}, ...['Session', 'User', 'Program', 'State', 'For', 'Statement'].map(name => el('th', { scope: 'col' }, name)))), body)))
  // A row that is drawn anew between press and release would swallow the click
  node.addEventListener('pointerdown', () => { pressed = true })
  addEventListener('pointerup', () => { setTimeout(() => { pressed = false }) })

  async function load() {
    if (loading) return
    loading = true
    clearTimeout(timer)
    try {
      activity = await api.activity(session)
      note.textContent = activity.note ?? ''
      note.hidden = !activity.note
      note.classList.remove('bad')
      status.textContent = `Seen at ${new Date().toLocaleTimeString('en-GB')}`
      if (!pressed) draw()
    } catch (error) {
      note.textContent = String(error)
      note.hidden = false
      note.classList.add('bad')
      status.textContent = 'Not up to date'
    }
    loading = false
    if (visible && auto.checked) timer = setTimeout(() => void load(), EVERY)
  }
  auto.addEventListener('change', () => { clearTimeout(timer); if (auto.checked) void load() })

  async function stop(peer: Peer, disconnect: boolean) {
    const who = `session ${peer.id} of ${peer.user || 'an unknown user'}${peer.program ? ` (${peer.program})` : ''}`
    const where = connection.production ? `${connection.name} is a production database. ` : ''
    const yes = await confirm(disconnect ? 'End session' : 'Stop statement',
      disconnect ? `${where}End ${who}? Its open transaction is rolled back and the program loses its connection.` : `${where}Stop the statement of ${who}? The program gets an error.`,
      disconnect ? 'End session' : 'Stop statement')
    if (!yes) return
    try { await api.stopSession(session, peer.key, peer.id, disconnect) } catch (error) {
      note.textContent = `Session ${peer.id}: ${error}`
      note.hidden = false
      note.classList.add('bad')
      return
    }
    await load()
  }

  function row(peer: Peer, level: number, holds: number): HTMLElement[] {
    const waiting = peer.blocked_by.length > 0
    const details = el('tr', { className: 'details', hidden: !open.has(peer.key) })
    const toggle = () => {
      if (!open.delete(peer.key)) open.add(peer.key)
      details.hidden = !open.has(peer.key)
      line.setAttribute('aria-expanded', String(!details.hidden))
    }
    const line = el('tr', {
      className: `entry-line${waiting ? ' waits' : ''}${holds ? ' holds' : ''}${peer.active ? '' : ' idle'}`, tabIndex: 0, 'data-key': peer.key, 'aria-expanded': String(open.has(peer.key)),
      onclick: () => { if (!getSelection()?.toString()) toggle() }, onkeydown: (e: Event) => { if ((e as KeyboardEvent).key === 'Enter' && e.target === line) toggle() },
      oncontextmenu: (e: Event) => openMenu(e as MouseEvent, [
        ...(peer.sql ? [['Copy statement', () => actions.copy(peer.sql!)], ['Open statement in a tab', () => actions.open(peer.sql!)]] as Entry[] : []),
        ...(readOnly ? [] : [...(peer.sql ? [null] : []), ...(peer.active ? [['Stop statement', () => void stop(peer, false)] as Entry] : []), ['End session', () => void stop(peer, true)] as Entry]),
      ]),
    }, el('td', { style: `--level:${level}` }, el('i', { className: 'arrow' }), peer.id), el('td', {}, peer.user), el('td', {}, peer.program || peer.client),
    el('td', {}, waiting ? `waits for ${peer.blocked_by.join(', ')}` : peer.state, ...(holds ? [el('small', {}, `holds up ${holds}`)] : [])),
    el('td', { className: 'number' }, time(peer.seconds)), el('td', {}, el('code', {}, (peer.sql ?? '').replace(/\s+/g, ' ').slice(0, 300))))
    const facts: [string, string][] = [
      ['Database', peer.database], ['Computer', peer.client], ['Waits for', peer.waits ?? ''], ['Transaction open for', time(peer.transaction_seconds)],
      ['Locks', peer.locks.slice(0, 60).map(l => `${l.granted ? '' : 'waiting: '}${l.object}, ${l.mode}`).join('\n') + (peer.locks.length > 60 ? `\nand ${peer.locks.length - 60} more` : '')],
      [peer.active ? 'Statement' : 'Last statement', peer.sql ?? ''],
    ]
    details.append(el('td', { colSpan: 6 }, el('dl', {}, ...facts.filter(([, text]) => text).flatMap(([name, text]) => [el('dt', {}, name), el('dd', {}, text)])),
      ...(readOnly ? [] : [el('div', { className: 'page-buttons' }, ...(peer.active ? [el('button', { type: 'button', onclick: () => void stop(peer, false) }, 'Stop statement')] : []),
        el('button', { type: 'button', onclick: () => void stop(peer, true) }, 'End session'))])))
    return [line, details]
  }

  function draw() {
    const focused = (document.activeElement as HTMLElement | null)?.closest<HTMLElement>('.entry-line')?.dataset.key
    const all = arrange(activity.sessions)
    const list = all.filter(({ peer, level, holds }) => which === 'all' || (which === 'active' ? peer.active || holds > 0 : level > 0 || holds > 0 || peer.blocked_by.length > 0))
    body.replaceChildren(...list.flatMap(({ peer, level, holds }) => row(peer, level, holds)))
    if (!list.length) body.append(el('tr', {}, el('td', { colSpan: 6, className: 'empty' }, which === 'waiting' ? 'Nobody waits for a lock.' : which === 'active' ? 'No session runs a statement.' : 'There are no other sessions.')))
    if (focused) [...body.querySelectorAll<HTMLElement>('.entry-line')].find(line => line.dataset.key === focused)?.focus({ preventScroll: true })
  }

  return {
    node,
    shown() { visible = true; void load() },
    hidden() { visible = false; clearTimeout(timer) },
  }
}
