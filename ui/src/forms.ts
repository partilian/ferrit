import { open as chooseFile, save } from '@tauri-apps/plugin-dialog'
import { api, type Connection, type Kind, type Format, type Settings, type Ssl, type Statement } from './api'
import { dialog, el } from './dom'
import type { Step } from './edits'
import { ACTIONS, type Action, type Keys, actionOf, chordOf, keysOf, objection, withKeys } from './keys'
import { look } from './update'

export const COLORS: [string, string][] = [
  ['gray', 'Gray'], ['green', 'Green'], ['blue', 'Blue'], ['violet', 'Violet'], ['yellow', 'Yellow'], ['red', 'Red'],
]

const field = (label: string, input: HTMLElement, hint = '') =>
  el('label', { className: 'field' }, el('span', {}, label), input, ...(hint ? [el('small', {}, hint)] : []))

const select = (options: [string, string][], value: string) =>
  el('select', {}, ...options.map(([id, text]) => el('option', { value: id, selected: id === value }, text)))

export function askPassword(connection: Connection): Promise<{ password: string; save: boolean } | undefined> {
  return dialog(`Password for ${connection.name}`, close => {
    const password = el('input', { type: 'password', autofocus: true, autocomplete: 'off' })
    const save = el('input', { type: 'checkbox' })
    const submit = (e: Event) => { e.preventDefault(); close({ password: password.value, save: save.checked }) }
    return [el('form', { onsubmit: submit },
      field(`Password of ${connection.target.user || 'the user'}`, password),
      el('label', { className: 'check' }, save, 'Save it in the password store of the system'),
      el('footer', {}, el('button', { type: 'button', onclick: () => close() }, 'Close'), el('button', { className: 'main' }, 'Connect')))]
  })
}

/** Resolves with the id of the saved connection. */
export function editConnection(old: Connection | null, folders: string[]): Promise<number | undefined> {
  const c: Connection = structuredClone(old ?? {
    id: 0, name: '', folder: '', color: 'gray', production: false,
    target: { kind: 'postgres', host: '', port: 0, database: '', user: '', ssl: 'prefer', autocommit: true, read_only: false },
  })
  return dialog(old ? 'Edit connection' : 'New connection', close => {
    const text = (value: string, more = {}) => el('input', { value, autocomplete: 'off', spellcheck: false, ...more })
    const kind = select([['mysql', 'MySQL or MariaDB'], ['oracle', 'Oracle'], ['postgres', 'PostgreSQL'], ['sqlite', 'SQLite']], c.target.kind)
    const name = text(c.name, { required: true, autofocus: true })
    const folder = text(c.folder, { list: 'folders' })
    const host = text(c.target.host)
    const port = text(c.target.port ? String(c.target.port) : '', { inputMode: 'numeric', pattern: '[0-9]{1,5}' })
    const database = text(c.target.database)
    const user = text(c.target.user)
    const password = el('input', { type: 'password', autocomplete: 'off', placeholder: old ? 'Not changed' : '' })
    const forget = el('input', { type: 'checkbox' })
    const ssl = select([
      ['prefer', 'If the server offers it'], ['require', 'Always, without checking the server'],
      ['verify-full', 'Always, and check the certificate'], ['disable', 'Never'],
    ], c.target.ssl)
    const production = el('input', { type: 'checkbox', checked: c.production })
    const autocommit = el('input', { type: 'checkbox', checked: c.target.autocommit })
    const readOnly = el('input', { type: 'checkbox', checked: c.target.read_only })
    const swatches = el('div', { className: 'swatches', role: 'radiogroup', 'aria-label': 'Color' }, ...COLORS.map(([id, label]) =>
      el('label', { title: label, 'data-color': id }, el('input', { type: 'radio', name: 'color', value: id, checked: id === c.color, 'aria-label': label }))))
    const color = () => swatches.querySelector<HTMLInputElement>('input:checked')?.value ?? 'gray'
    const message = el('p', { className: 'message', role: 'status' })
    const databaseField = field('', database)
    const server = el('div', { className: 'pair' }, field('Host', host), field('Port', port))
    const login = el('div', { className: 'pair' }, field('User', user), field('Password', password))
    const forgetField = el('label', { className: 'check' }, forget, 'Ask for the password every time')
    const sslField = field('Encryption', ssl)
    const browse = el('button', { type: 'button', onclick: async () => {
      const file = await chooseFile({ title: 'Choose a SQLite file' })
      if (typeof file === 'string') database.value = file
    } }, 'Choose file')
    databaseField.append(browse)

    const adapt = () => {
      const k = kind.value as Kind
      const file = k === 'sqlite'
      server.hidden = login.hidden = forgetField.hidden = file
      browse.hidden = !file
      sslField.hidden = k !== 'postgres' && k !== 'mysql'
      databaseField.firstElementChild!.textContent = { mysql: 'Database, or empty', oracle: 'Service, or TNS name without a host', postgres: 'Database', sqlite: 'File' }[k]
      port.placeholder = { mysql: '3306', oracle: '1521', postgres: '5432', sqlite: '' }[k]
      host.placeholder = k === 'postgres' || k === 'mysql' ? 'localhost' : ''
    }
    kind.addEventListener('change', adapt)
    const commits = () => { autocommit.disabled = readOnly.checked }
    readOnly.addEventListener('change', commits)
    commits()
    production.addEventListener('change', () => {
      if (!production.checked) return
      autocommit.checked = false
      swatches.querySelector<HTMLInputElement>('[value=red]')!.checked = true
    })
    adapt()

    const read = (): Connection => ({
      ...c, name: name.value.trim(), folder: folder.value.trim(), color: color(), production: production.checked,
      target: {
        kind: kind.value as Kind, host: host.value.trim(), port: Number(port.value) || 0, database: database.value.trim(),
        user: user.value.trim(), ssl: ssl.value as Ssl, autocommit: autocommit.checked, read_only: readOnly.checked,
      },
    })
    const say = (text: string, state = '') => { message.textContent = text; message.dataset.state = state }
    const test = el('button', { type: 'button', onclick: async () => {
      say('Connecting…')
      test.disabled = true
      try { say(`Connected to ${await api.testConnection(read(), password.value || null)}.`, 'good') }
      catch (error) { say(String(error), 'bad') }
      test.disabled = false
    } }, 'Test connection')
    const submit = async (e: Event) => {
      e.preventDefault()
      try { close(await api.saveConnection(read(), forget.checked ? '' : password.value || null)) }
      catch (error) { say(String(error), 'bad') }
    }
    return [el('form', { onsubmit: submit },
      el('div', { className: 'pair' }, field('Name', name), field('Database type', kind)),
      server, databaseField, login, forgetField, sslField,
      field('Folder', folder, 'Connections with the same folder are listed together.'),
      el('datalist', { id: 'folders' }, ...folders.map(value => el('option', { value }))),
      el('div', { className: 'field' }, el('span', {}, 'Color of the window frame'), swatches),
      el('label', { className: 'check' }, production, 'This is a production database'),
      el('label', { className: 'check' }, readOnly, 'Read-only: Ferrit runs only queries'),
      el('label', { className: 'check' }, autocommit, 'Commit after every statement'),
      message,
      el('footer', {}, test, el('span', { className: 'gap' }),
        el('button', { type: 'button', onclick: () => close() }, 'Close'), el('button', { className: 'main' }, 'Save')))]
  })
}

/** A list of all actions with a button for each. A click on it waits for the new keys. */
function keyList(old: Keys): { box: HTMLElement; read: () => Keys } {
  let keys = old
  let waiting: Action | undefined
  const message = el('p', { className: 'message', role: 'status', 'data-state': 'bad' })
  const rows = ACTIONS.map(([id, label, standard]) => {
    const button = el('button', { type: 'button', className: 'keys' })
    const reset = el('button', { type: 'button', title: `Back to ${standard}`, 'aria-label': `${label}: back to ${standard}`, onclick: () => { line.after(message); set(id, standard); button.focus() } }, 'Reset')
    button.addEventListener('click', () => { waiting = id; message.textContent = ''; line.after(message); draw() })
    button.addEventListener('blur', () => { if (waiting === id) { waiting = undefined; draw() } })
    button.addEventListener('keydown', e => {
      if (waiting !== id || ['Control', 'Shift', 'Alt', 'AltGraph', 'Meta'].includes(e.key)) return
      // Goes on to the next button, as everywhere
      if (e.key === 'Tab' && !e.ctrlKey && !e.altKey) return
      e.preventDefault()
      e.stopPropagation()
      if (e.key === 'Escape') { waiting = undefined; message.textContent = ''; draw() }
      else if (e.key === 'Backspace' || e.key === 'Delete') set(id, '')
      else {
        const chord = e.getModifierState('AltGraph') ? undefined : chordOf(e)
        if (chord) set(id, chord)
        else message.textContent = 'This key cannot be used.'
      }
    })
    const line = el('div', { className: 'key-line' }, el('span', {}, label), reset, button)
    return { id, label, button, reset, line }
  })
  const draw = () => {
    for (const { id, label, button, reset } of rows) {
      const chord = keysOf(id, keys)
      button.textContent = waiting === id ? 'Press the keys' : chord || 'None'
      button.classList.toggle('waiting', waiting === id)
      button.setAttribute('aria-label', `${label}: ${button.textContent}`)
      reset.hidden = keys[id] === undefined
    }
  }
  const set = (id: Action, chord: string) => {
    const other = actionOf(chord, keys)
    const problem = other && other !== id ? `${chord} is already used for "${ACTIONS.find(([a]) => a === other)![1]}".` : chord ? objection(chord) : undefined
    message.textContent = problem ?? ''
    if (problem) return
    keys = withKeys(keys, id, chord)
    waiting = undefined
    draw()
  }
  draw()
  const box = el('details', { className: 'key-list' }, el('summary', {}, 'Keyboard shortcuts'),
    el('small', {}, 'Click on the keys and press others. Backspace removes them, Esc leaves them as they are.'), ...rows.map(row => row.line))
  return { box, read: () => keys }
}

export async function editSettings(old: Settings): Promise<Settings | undefined> {
  const installed = await api.fonts().catch((): string[] => [])
  return dialog('Settings', close => {
    const names = old.font && !installed.includes(old.font) ? [old.font, ...installed] : installed
    const face = select([['', 'Standard'], ...names.map((name): [string, string] => [name, installed.includes(name) ? name : `${name}, not installed`])], old.font)
    const keys = keyList(old.keys)
    const theme = select([['system', 'Same as Windows'], ['light', 'Light'], ['dark', 'Dark']], old.theme)
    const font = el('input', { type: 'number', min: '10', max: '28', value: String(old.font_size), required: true })
    const page = el('input', { type: 'number', min: '50', max: '10000', value: String(old.page_size), required: true })
    const client = el('input', { value: old.oracle_client, spellcheck: false })
    const browse = el('button', { type: 'button', onclick: async () => {
      const folder = await chooseFile({ title: 'Choose the Oracle Instant Client folder', directory: true })
      if (typeof folder === 'string') client.value = folder
    } }, 'Choose folder')
    const updates = el('input', { type: 'checkbox', checked: old.check_updates })
    const version = el('span', { role: 'status' })
    void api.about().then(about => { version.textContent = `This is Ferrit ${about.version}.` })
    const check = el('button', { type: 'button', onclick: async () => {
      check.disabled = true
      version.textContent = 'Asking GitHub…'
      try { const news = await look(); version.textContent = news ? `Ferrit ${news.version} is there. "Update" is at the bottom of the sidebar.` : 'You have the latest version.' }
      catch (error) { version.textContent = `Cannot find out: ${error}` }
      check.disabled = false
    } }, 'Check now')
    const message = el('p', { className: 'message', role: 'status', 'data-state': 'bad' })
    const submit = async (e: Event) => {
      e.preventDefault()
      const settings: Settings = {
        theme: theme.value as Settings['theme'], font: face.value, font_size: Number(font.value), page_size: Number(page.value), oracle_client: client.value.trim(), check_updates: updates.checked, keys: keys.read(),
      }
      try { await api.saveSettings(settings); close(settings) } catch (error) { message.textContent = String(error) }
    }
    const clientField = field('Oracle Instant Client', client)
    clientField.append(browse, el('small', {}, 'Leave it empty if the client is in PATH. A change needs a restart of Ferrit once Oracle was used.'))
    return [el('form', { onsubmit: submit },
      field('Theme', theme),
      el('div', { className: 'pair' }, field('Font for SQL and values', face), field('Font size in the editor', font)),
      field('Rows to load at a time', page, 'More rows follow when you scroll down.'), clientField,
      el('div', { className: 'field' }, el('span', {}, 'Updates'),
        el('label', { className: 'check' }, updates, 'Ask GitHub for a new version at the start and once a day'), el('div', { className: 'version' }, version, check)), keys.box, message,
      el('footer', {}, el('button', { type: 'button', onclick: () => close() }, 'Close'), el('button', { className: 'main' }, 'Save')))]
  })
}

/** Shows statements that may do great damage. The safe answer has the focus. */
export async function confirmRisks(connection: Connection, statements: Statement[]): Promise<boolean> {
  const all = statements.filter(s => s.risk === 'all-rows')
  const structure = statements.filter(s => s.risk === 'structure')
  const list = (title: string, some: Statement[]) => some.length
    ? [el('p', {}, title), el('pre', { className: 'value risks' }, some.map(s => s.sql.length > 600 ? `${s.sql.slice(0, 600)}…` : s.sql).join('\n\n'))] : []
  const yes = await dialog<boolean>(`Run this on ${connection.name}?`, close => [
    ...(connection.production ? [el('p', { className: 'production' }, 'This is a production database.')] : []),
    ...list(all.length === 1 ? 'This statement has no WHERE and changes all rows:' : 'These statements have no WHERE and change all rows:', all),
    ...list(structure.length === 1 ? 'This statement changes the structure or the rights:' : 'These statements change the structure or the rights:', structure),
    el('footer', {}, el('button', { type: 'button', autofocus: true, onclick: () => close(false) }, 'Do not run'),
      el('button', { type: 'button', className: 'danger', onclick: () => close(true) }, 'Run')),
  ])
  return yes === true
}

const FORMATS: [Format, string, string][] = [
  ['excel', 'Excel workbook', 'xlsx'], ['csv', 'CSV with commas', 'csv'], ['csv-semicolon', 'CSV with semicolons', 'csv'], ['json', 'JSON', 'json'],
]

export async function askExport(name: string, rows: string): Promise<{ format: Format; path: string } | undefined> {
  const last = localStorage.getItem('export-format') ?? 'excel'
  const format = await dialog<Format>('Export the result', close => {
    const choices = FORMATS.map(([id, label]) =>
      el('label', { className: 'check' }, el('input', { type: 'radio', name: 'format', value: id, checked: id === last }), label))
    const form = el('form', { onsubmit: (e: Event) => { e.preventDefault(); close(new FormData(form).get('format') as Format) } },
      el('p', {}, rows), ...choices,
      el('footer', {}, el('button', { type: 'button', onclick: () => close() }, 'Close'), el('button', { className: 'main' }, 'Choose file')))
    return [form]
  })
  if (!format) return undefined
  localStorage.setItem('export-format', format)
  const [, label, extension] = FORMATS.find(([id]) => id === format)!
  const path = await save({ title: 'Export the result', defaultPath: `${name}.${extension}`, filters: [{ name: label, extensions: [extension] }] })
  return path ? { format, path } : undefined
}

/** A larger field for long values, and the way to NULL. Resolves with undefined if nothing should change. */
export function editValue(name: string, value: string | null, nullable: boolean): Promise<{ value: string | null } | undefined> {
  return dialog(name, close => {
    const text = el('textarea', { value: value ?? '', spellcheck: false, autofocus: true, 'aria-label': `New value of ${name}` })
    const none = el('input', { type: 'checkbox', checked: value === null })
    const adapt = () => { text.disabled = none.checked }
    none.addEventListener('change', adapt)
    adapt()
    const submit = (e: Event) => { e.preventDefault(); close({ value: none.checked ? null : text.value }) }
    return [el('form', { onsubmit: submit }, el('div', { className: 'field' }, text),
      ...(nullable || value === null ? [el('label', { className: 'check' }, none, 'NULL, no value')] : []),
      el('footer', {}, el('button', { type: 'button', onclick: () => close() }, 'Close'), el('button', { className: 'main' }, 'Change')))]
  })
}

/** Shows the statements before they run. */
export async function confirmEdits(connection: Connection, steps: Step[], commits: boolean): Promise<boolean> {
  const rows = (kind: Step['kind'], verb: string) => {
    const n = steps.filter(s => s.kind === kind).length
    return n ? [`${verb} ${n === 1 ? 'one row' : `${n} rows`}`] : []
  }
  const what = [...rows('update', 'change'), ...rows('insert', 'add'), ...rows('delete', 'delete')]
  const list = what.length > 1 ? `${what.slice(0, -1).join(', ')} and ${what.at(-1)}` : what[0]
  const deletes = steps.some(s => s.kind === 'delete')
  const yes = await dialog<boolean>(`Save changes to ${connection.name}?`, close => [
    ...(connection.production ? [el('p', { className: 'production' }, 'This is a production database.')] : []),
    el('p', {}, `These statements ${list}, all or nothing. ${commits ? 'They are committed at once.' : 'They wait for Commit after that.'}`),
    ...(deletes ? [el('p', {}, 'If other tables are set up that way, their rows that belong to a deleted one go too.')] : []),
    el('pre', { className: 'value edits', tabIndex: 0 }, steps.map(s => `${s.sql};`).join('\n')),
    el('footer', {}, el('button', { type: 'button', autofocus: true, onclick: () => close(false) }, 'Go back'),
      el('button', { type: 'button', className: connection.production || deletes ? 'danger' : 'main', onclick: () => close(true) }, 'Save')),
  ])
  return yes === true
}
