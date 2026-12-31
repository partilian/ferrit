// Turns values that somebody has typed into the table into UPDATE statements.

import type { Column, EditTarget, Kind, Row } from './api'
import { written } from './names.ts'

/** New values by the row as it was read and the number of the column. */
export type Changes = Map<Row, Map<number, string | null>>

/** Everything in the table that is not saved yet. */
export interface Edits {
  changes: Changes
  /** New rows. A column without an entry in `changes` gets its default. */
  added: Row[]
  removed: Set<Row>
}
export const emptyEdits = (): Edits => ({ changes: new Map(), added: [], removed: new Set() })

export interface Step {
  kind: 'update' | 'insert' | 'delete'
  row: Row
  /** Columns of the result that come back, from the statement itself or from `read`. */
  columns: number[]
  sql: string
  read: string | null
}

export function count({ changes, added, removed }: Edits): { values: number; rows: number; added: number; removed: number; all: number } {
  let values = 0
  let rows = 0
  for (const [row, cells] of changes) if (!added.includes(row)) { values += cells.size; rows++ }
  return { values, rows, added: added.length, removed: removed.size, all: values + added.length + removed.size }
}

/** Notes a value, or forgets the change if it is the old value again. */
export function note({ changes, added }: Edits, row: Row, column: number, value: string | null) {
  const cells = changes.get(row) ?? new Map<number, string | null>()
  // NULL in a new row is something else than its default
  if (value === row[column] && !added.includes(row)) cells.delete(column)
  else cells.set(column, value)
  if (cells.size) changes.set(row, cells)
  else changes.delete(row)
}

/** Takes back the change of one value. A new row then has the default there. */
export function forget({ changes }: Edits, row: Row, column: number) {
  const cells = changes.get(row)
  cells?.delete(column)
  if (!cells?.size) changes.delete(row)
}

/** Marks rows for deletion, or takes that back if all of them are marked. New rows just go away. */
export function remove(edits: Edits, rows: Row[]) {
  const isNew = new Set(edits.added)
  const old = rows.filter(row => !isNew.has(row))
  const back = old.length > 0 && old.length === rows.length && old.every(row => edits.removed.has(row))
  for (const row of rows) {
    if (back) { edits.removed.delete(row); continue }
    edits.changes.delete(row)
    if (!isNew.has(row)) edits.removed.add(row)
  }
  const gone = new Set(rows)
  edits.added = edits.added.filter(row => !gone.has(row))
}

const NUMBER = /^-?\d+(\.\d+)?$/

/** A text exactly as it is, whatever is in it. */
export function text(value: string, kind: Kind): string {
  const quoted = `'${value.replaceAll("'", "''")}'`
  if (!value.includes('\\')) return quoted
  if (kind === 'postgres') return `E${quoted.replaceAll('\\', '\\\\')}`
  return kind === 'mysql' ? quoted.replaceAll('\\', '\\\\') : quoted
}

const literal = (value: string | null, column: Column, kind: Kind) =>
  value === null ? 'NULL' : column.numeric && NUMBER.test(value) ? value : kind === 'oracle' ? oracle(value, column) : text(value, kind)

const bytes = (value: string) => new TextEncoder().encode(value).length

/** Oracle would read dates as the settings of the session say, and takes at most 4000 bytes in one text. */
function oracle(value: string, { type }: Column): string {
  const quoted = text(value, 'oracle')
  const time = /^TIMESTAMP.*TIME ZONE/.test(type) ? ['TIMESTAMP_TZ', '.FF TZH:TZM'] : /^TIMESTAMP/.test(type) ? ['TIMESTAMP', '.FF'] : type === 'DATE' ? ['DATE', ''] : null
  if (time) return `TO_${time[0]}(${quoted}, 'YYYY-MM-DD HH24:MI:SS${time[1]}')`
  if (/^INTERVAL DAY/.test(type)) return `TO_DSINTERVAL(${quoted})`
  if (/^INTERVAL YEAR/.test(type)) return `TO_YMINTERVAL(${quoted})`
  const national = /^N(CLOB|CHAR|VARCHAR)/.test(type) && /[^\x00-\x7f]/.test(value) ? 'N' : ''
  if (!/CLOB$/.test(type) && bytes(value) <= 4000) return national + quoted
  if (!value) return 'EMPTY_CLOB()'
  // No character is longer than four bytes
  const signs = [...value]
  const pieces = Array.from({ length: Math.ceil(signs.length / 1000) }, (_, i) => signs.slice(i * 1000, i * 1000 + 1000).join(''))
  return pieces.map(piece => `TO_${national}CLOB(${national}${text(piece, 'oracle')})`).join(' || ')
}

/** Types of Oracle that can be written as a text. */
const ORACLE = /^(N?VARCHAR2|N?CHAR|N?CLOB|LONG$|NUMBER|FLOAT|BINARY_FLOAT|BINARY_DOUBLE|DATE|TIMESTAMP|INTERVAL|U?ROWID|BOOLEAN|JSON)/

/** Types of PostgreSQL that cannot be compared. */
const NO_EQUALITY = /^(json|xml|point|polygon|path|line|lseg|box|circle|_json|_xml|_point)$/

/** The condition that a column still has the value on the screen. None if that cannot be said for certain. */
function still(name: string, value: string | null, column: Column, kind: Kind): string | null {
  if (value === null) return `${name} IS NULL`
  if (kind === 'postgres') {
    if (NO_EQUALITY.test(column.type)) return `${name}::text = ${text(value, kind)}`
    // An unquoted 0.1 would be more exact than the value in the column
    return `${name} = ${/^float/.test(column.type) ? text(value, kind) : literal(value, column, kind)}`
  }
  if (kind === 'mysql') {
    if (column.type === 'float') return null
    if (column.type === 'json') return `CAST(${name} AS CHAR) = ${text(value, kind)}`
    return `${name} = ${literal(value, column, kind)}`
  }
  if (kind === 'oracle') {
    if (column.type === 'LONG') return null
    if (column.type === 'JSON') return `DBMS_LOB.COMPARE(JSON_SERIALIZE(${name} RETURNING CLOB), ${literal(value, { ...column, type: 'CLOB' }, kind)}) = 0`
    if (/CLOB$/.test(column.type)) return `DBMS_LOB.COMPARE(${name}, ${literal(value, column, kind)}) = 0`
    if (/CHAR/.test(column.type) && bytes(value) > 4000) return `DBMS_LOB.COMPARE(TO_CLOB(${name}), ${literal(value, column, kind)}) = 0`
    return `${name} = ${literal(value, column, kind)}`
  }
  return column.numeric && NUMBER.test(value) ? `${name} = ${value}` : `CAST(${name} AS TEXT) = ${text(value, kind)}`
}

/** Why a value cannot be changed, or null if it can. */
export function obstacle(target: EditTarget, columns: Column[], row: Row, index: number, kind: Kind, isNew = false): string | null {
  const column = target.columns[index]
  if (!column) return `${columns[index].name} is computed by the query.`
  if (column.computed) return `${column.name} is computed by the database.`
  if (target.columns.filter(c => c?.name === column.name).length > 1) return `${column.name} is in the result more than once.`
  if (kind === 'oracle') {
    if (/^(BLOB|BFILE|RAW|LONG RAW)/.test(columns[index].type)) return 'Binary values cannot be changed here.'
    if (!ORACLE.test(columns[index].type)) return `Values of the type ${columns[index].type} cannot be changed here.`
  } else if (kind !== 'postgres' && (/blob|binary|bit|geometry/i.test(`${column.type} ${columns[index].type}`) || /^0x[0-9A-F]*( |…|$)/.test(row[index] ?? ''))) return 'Binary values cannot be changed here.'
  return isNew ? null : lost(target, row)
}

/** Why a row cannot be found again. */
export const lost = (target: EditTarget, row: Row) => target.columns.some((c, i) => c?.primary_key && row[i] === null) ? 'The row has no primary key.' : null

/** The values of a row for a new one, without its key and what cannot be set. */
export function copyOf(target: EditTarget, columns: Column[], row: Row, value: (column: number) => string | null, kind: Kind): Map<number, string | null> {
  return new Map(target.columns.flatMap((c, i) => c && !c.primary_key && !obstacle(target, columns, row, i, kind, true) ? [[i, value(i)] as [number, string | null]] : []))
}

/**
 * One statement for each row. Deletions come first and new rows last, so that a new row can
 * have what a deleted one has given free. An UPDATE finds its row only while the changed
 * values are still those on the screen.
 */
export function steps(target: EditTarget, columns: Column[], { changes, added, removed }: Edits, kind: Kind): Step[] {
  const table = [target.schema, target.table].filter(Boolean).map(part => written(part, kind)).join('.')
  const name = (i: number) => written(target.columns[i]!.name, kind)
  const keys = target.columns.flatMap((c, i) => c?.primary_key ? [i] : [])
  const known = target.columns.flatMap((c, i) => c ? [i] : [])
  const all = known.map(name).join(', ')
  const where = (value: (i: number) => string | null) => keys.map(i => `${name(i)} = ${literal(value(i), columns[i], kind)}`).join(' AND ')
  const isNew = new Set(added)

  const deletions = [...removed].map((row): Step => ({ kind: 'delete', row, columns: [], sql: `DELETE FROM ${table} WHERE ${where(i => row[i])}`, read: null }))
  const updates = [...changes].filter(([row]) => !isNew.has(row) && !removed.has(row)).map(([row, cells]): Step => {
    const set = [...cells].map(([i, value]) => `${name(i)} = ${literal(value, columns[i], kind)}`)
    const same = [...cells.keys()].filter(i => !keys.includes(i)).flatMap(i => still(name(i), row[i], columns[i], kind) ?? [])
    return {
      kind: 'update', row, columns: known,
      sql: `UPDATE ${table} SET ${set.join(', ')} WHERE ${[where(i => row[i]), ...same].join(' AND ')}`,
      read: `SELECT ${all} FROM ${table} WHERE ${where(i => cells.has(i) ? cells.get(i)! : row[i])}`,
    }
  })
  const insertions = added.map((row): Step => {
    const cells = [...changes.get(row) ?? []].sort(([a], [b]) => a - b)
    const values = cells.length ? `(${cells.map(([i]) => name(i)).join(', ')}) VALUES (${cells.map(([i, value]) => literal(value, columns[i], kind)).join(', ')})`
      : kind === 'mysql' ? '() VALUES ()' : kind === 'oracle' ? `(${name(known.find(i => !target.columns[i]!.computed)!)}) VALUES (DEFAULT)` : 'DEFAULT VALUES'
    const insert = `INSERT INTO ${table} ${values}`
    // Oracle tells the ROWID of the new row, which the program puts in
    if (kind === 'oracle') return { kind: 'insert', row, columns: known, sql: insert, read: `SELECT ${all} FROM ${table} WHERE ROWID = :row_id` }
    if (kind !== 'mysql') return { kind: 'insert', row, columns: known, sql: `${insert} RETURNING ${all}`, read: null }
    // MySQL returns nothing, but remembers the number it has given
    const open = keys.filter(i => (changes.get(row)?.get(i) ?? null) === null)
    const key = (i: number) => `${name(i)} = ${open.includes(i) ? 'LAST_INSERT_ID()' : literal(changes.get(row)!.get(i)!, columns[i], kind)}`
    return { kind: 'insert', row, columns: known, sql: insert, read: open.length > 1 ? null : `SELECT ${all} FROM ${table} WHERE ${keys.map(key).join(' AND ')}` }
  })
  return [...deletions, ...updates, ...insertions]
}
