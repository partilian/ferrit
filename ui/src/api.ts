import type { Keys } from './keys'
import { Channel, invoke } from '@tauri-apps/api/core'

export type Kind = 'mysql' | 'oracle' | 'postgres' | 'sqlite'
export type Ssl = 'disable' | 'prefer' | 'require' | 'verify-full'

export interface Target {
  kind: Kind
  host: string
  port: number
  database: string
  user: string
  ssl: Ssl
  autocommit: boolean
  read_only: boolean
}

export interface Connection {
  id: number
  name: string
  folder: string
  color: string
  production: boolean
  target: Target
}

/** Where the values of a column come from, in the words of the database. */
export interface Origin { schema: string; table: string; column: string }
export interface Column { name: string; type: string; numeric: boolean; origin?: Origin }
export type Row = (string | null)[]

export interface Answer {
  columns: Column[]
  rows: Row[]
  more: boolean
  affected: number | null
  /** What the statement printed. */
  output: string[]
  in_transaction: boolean | null
  ms: number
}

export type ObjectKind = 'table' | 'view' | 'index' | 'sequence' | 'procedure' | 'function' | 'package'
export interface DbObject { name: string; kind: ObjectKind }
export interface TableColumn { name: string; type: string; nullable: boolean; primary_key: boolean; computed: boolean }
/** The one table behind a result. */
export interface EditTarget { schema: string; table: string; columns: (TableColumn | null)[] }
export interface Parameter { name: string; type: string; direction: string; optional: boolean }
export interface Routine { name: string; kind: ObjectKind; parameters: Parameter[]; returns: string | null }
/** Rows and time are those of all runs of a step together. */
export interface PlanNode {
  title: string
  rows: number | null
  cost: number | null
  actual_rows: number | null
  ms: number | null
  notes: [string, string][]
  children: PlanNode[]
}
export interface Plan { nodes: PlanNode[]; text: string; measured: boolean; notes: [string, string][] }
export interface Lock { object: string; mode: string; granted: boolean }
/** A session of the server. `key` names exactly this one, `id` may be used again. */
export interface Peer {
  key: string
  id: string
  user: string
  database: string
  program: string
  client: string
  state: string
  active: boolean
  seconds: number | null
  transaction_seconds: number | null
  sql: string | null
  waits: string | null
  blocked_by: string[]
  locks: Lock[]
}
export interface Activity { sessions: Peer[]; note: string | null }
export interface Snippet { id: number; name: string; text: string }
export type Risk = 'all-rows' | 'structure'
export interface Statement { start: number; end: number; sql: string; risk: Risk | null; reads: boolean }
export interface Table { name: string; columns: [string, string][] }
export type Format = 'csv' | 'csv-semicolon' | 'excel' | 'json'
export interface Exported { rows: number; shortened: number }
export interface HistoryEntry { id: number; at: number; connection: string; sql: string; ms: number; error: string | null }
export interface Settings { theme: 'system' | 'light' | 'dark'; font: string; font_size: number; page_size: number; oracle_client: string; check_updates: boolean; keys: Keys }
export interface News { version: string; notes: string }
export interface About { version: string; installed: boolean }
export type Opened = { result: 'needs-password' } | { result: 'session'; session: number; server: string }

export const api = {
  split: (text: string, kind: Kind) => invoke<Statement[]>('split', { text, kind }),
  connections: () => invoke<Connection[]>('connections'),
  saveConnection: (connection: Connection, password: string | null) => invoke<number>('save_connection', { connection, password }),
  deleteConnection: (id: number) => invoke<void>('delete_connection', { id }),
  testConnection: (connection: Connection, password: string | null) => invoke<string>('test_connection', { connection, password }),
  open: (id: number, password: string | null) => invoke<Opened>('open', { id, password }),
  close: (session: number) => invoke<void>('close', { session }),
  openTab: (session: number, schema: string | null) => invoke<number>('open_tab', { session, schema }),
  closeTab: (tab: number) => invoke<void>('close_tab', { tab }),
  run: (tab: number, sql: string, page: number) => invoke<Answer>('run', { tab, sql, page }),
  more: (tab: number) => invoke<Answer>('more', { tab }),
  cancel: (tab: number) => invoke<void>('cancel', { tab }),
  inTransaction: (tab: number) => invoke<boolean>('in_transaction', { tab }),
  commit: (tab: number) => invoke<boolean>('commit', { tab }),
  rollback: (tab: number) => invoke<boolean>('rollback', { tab }),
  export: (tab: number, path: string, format: Format, columns: Column[], rows: Row[], more: boolean) =>
    invoke<Exported>('export', { tab, path, format, columns, rows, more }),
  catalog: (session: number, schema: string) => invoke<Table[]>('catalog', { session, schema }),
  schemas: (session: number) => invoke<[string[], string | null]>('schemas', { session }),
  useSchema: (tab: number, schema: string) => invoke<void>('use_schema', { tab, schema }),
  objects: (session: number, schema: string) => invoke<DbObject[]>('objects', { session, schema }),
  tableColumns: (session: number, schema: string, table: string) => invoke<TableColumn[]>('table_columns', { session, schema, table }),
  ddl: (session: number, schema: string, name: string, kind: ObjectKind) => invoke<string>('ddl', { session, schema, name, kind }),
  routines: (session: number, schema: string, name: string, kind: ObjectKind) => invoke<Routine[]>('routines', { session, schema, name, kind }),
  plan: (tab: number, sql: string, measure: boolean) => invoke<Plan>('plan', { tab, sql, measure }),
  activity: (session: number) => invoke<Activity>('activity', { session }),
  stopSession: (session: number, key: string, id: string, disconnect: boolean) => invoke<void>('stop_session', { session, key, id, disconnect }),
  snippets: () => invoke<Snippet[]>('snippets'),
  saveSnippet: (snippet: Snippet) => invoke<void>('save_snippet', { snippet }),
  deleteSnippet: (id: number) => invoke<void>('delete_snippet', { id }),
  editTarget: (tab: number, origins: (Origin | null)[]) => invoke<EditTarget>('edit_target', { tab, origins }),
  saveRows: (tab: number, changes: { sql: string; read: string | null }[]) => invoke<{ rows: (Row | null)[]; in_transaction: boolean }>('save_rows', { tab, changes }),
  history: (search: string, connection: string) => invoke<HistoryEntry[]>('history', { search, connection }),
  fonts: () => invoke<string[]>('fonts'),
  clearHistory: () => invoke<void>('clear_history'),
  about: () => invoke<About>('about'),
  checkUpdate: () => invoke<News | null>('check_update'),
  downloadUpdate: (progress: (percent: number) => void) => invoke<void>('download_update', { progress: new Channel(progress) }),
  installUpdate: () => invoke<void>('install_update'),
  openReleasePage: () => invoke<void>('open_release_page'),
  settings: () => invoke<Settings>('settings'),
  saveSettings: (settings: Settings) => invoke<void>('save_settings', { settings }),
}
