// Turns values that somebody has typed into the table into UPDATE statements.

import type { Column, EditTarget, Kind, Row } from './api'
import { written } from './names.ts'

/** New values by the row as it was read and the number of the column. */
export type Changes = Map<Row, Map<number, string | null>>

export interface RowEdit { row: Row; /** Columns of the result that `read` returns. */ columns: number[]; update: string; read: string }

export const count = (changes: Changes) => [...changes.values()].reduce((sum, cells) => sum + cells.size, 0)

/** Notes a value, or forgets the change if it is the old value again. */
export function note(changes: Changes, row: Row, column: number, value: string | null) {
  const cells = changes.get(row) ?? new Map<number, string | null>()
  if (value === row[column]) cells.delete(column)
  else cells.set(column, value)
  if (cells.size) changes.set(row, cells)
  else changes.delete(row)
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
  value === null ? 'NULL' : column.numeric && NUMBER.test(value) ? value : text(value, kind)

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
  return column.numeric && NUMBER.test(value) ? `${name} = ${value}` : `CAST(${name} AS TEXT) = ${text(value, kind)}`
}

/** Why a value cannot be changed, or null if it can. */
export function obstacle(target: EditTarget, columns: Column[], row: Row, index: number, kind: Kind): string | null {
  const column = target.columns[index]
  if (!column) return `${columns[index].name} is computed by the query.`
  if (column.computed) return `${column.name} is computed by the database.`
  if (target.columns.filter(c => c?.name === column.name).length > 1) return `${column.name} is in the result more than once.`
  if (kind !== 'postgres' && (/blob|binary|bit|geometry/i.test(`${column.type} ${columns[index].type}`) || /^0x[0-9A-F]*( |…|$)/.test(row[index] ?? ''))) return 'Binary values cannot be changed here.'
  if (target.columns.some((c, i) => c?.primary_key && row[i] === null)) return 'The row has no primary key.'
  return null
}

/** One UPDATE for each row. It finds its row only while the changed values are still those on the screen. */
export function statements(target: EditTarget, columns: Column[], changes: Changes, kind: Kind): RowEdit[] {
  const table = [target.schema, target.table].filter(Boolean).map(part => written(part, kind)).join('.')
  const name = (i: number) => written(target.columns[i]!.name, kind)
  const keys = target.columns.flatMap((c, i) => c?.primary_key ? [i] : [])
  const known = target.columns.flatMap((c, i) => c ? [i] : [])
  return [...changes].map(([row, cells]) => {
    const set = [...cells].map(([i, value]) => `${name(i)} = ${literal(value, columns[i], kind)}`)
    const where = (value: (i: number) => string | null) => keys.map(i => `${name(i)} = ${literal(value(i), columns[i], kind)}`)
    const same = [...cells.keys()].filter(i => !keys.includes(i)).flatMap(i => still(name(i), row[i], columns[i], kind) ?? [])
    return {
      row, columns: known,
      update: `UPDATE ${table} SET ${set.join(', ')} WHERE ${[...where(i => row[i]), ...same].join(' AND ')}`,
      read: `SELECT ${known.map(name).join(', ')} FROM ${table} WHERE ${where(i => cells.has(i) ? cells.get(i)! : row[i]).join(' AND ')}`,
    }
  })
}

