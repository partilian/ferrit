// Sorts and filters the rows a table has loaded. The rows themselves stay as they are,
// so an export and the loading of more rows know nothing of it.

import type { Column, Kind, Row } from './api'
import { quoted, written } from './names.ts'

export interface Only { column: number; value: string | null; not: boolean }
export interface View { sort: { column: number; down: boolean } | null; text: string; only: Only[] }

export const emptyView = (): View => ({ sort: null, text: '', only: [] })
export const isActive = (view: View) => view.sort !== null || view.text.trim() !== '' || view.only.length > 0

/** From rising to falling to the order of the database. */
export function nextSort(sort: View['sort'], column: number): View['sort'] {
  if (sort?.column !== column) return { column, down: false }
  return sort.down ? null : { column, down: true }
}

/** Asking for a value replaces an earlier value of the column, leaving out adds up. */
export function addOnly(list: Only[], next: Only): Only[] {
  return [...list.filter(o => o.column !== next.column || o.not && next.not && o.value !== next.value), next]
}

const words = new Intl.Collator(undefined, { sensitivity: 'variant' })

export function apply(rows: Row[], columns: Column[], view: View): Row[] {
  if (!isActive(view)) return rows
  const text = view.text.trim().toLowerCase()
  const found = rows.filter(row => view.only.every(o => (row[o.column] === o.value) !== o.not)
    && (!text || row.some(value => value !== null && value.toLowerCase().includes(text))))
  if (!view.sort) return found
  const { column, down } = view.sort
  const numeric = columns[column].numeric
  const keys = found.map(row => {
    const value = row[column]
    const number = numeric && value !== null ? Number(value) : NaN
    return { row, value, number }
  })
  const sign = down ? -1 : 1
  return keys.sort((a, b) => {
    // Without a value, or no number in a column of numbers: always at the end
    if (a.value === null || b.value === null) return Number(a.value === null) - Number(b.value === null)
    if (numeric) {
      const [x, y] = [Number.isNaN(a.number), Number.isNaN(b.number)]
      if (x !== y) return Number(x) - Number(y)
      if (!x && a.number !== b.number) return sign * (a.number < b.number ? -1 : 1)
    }
    return sign * words.compare(a.value, b.value)
  }).map(key => key.row)
}

/** The drivers shorten long binary values, and those must not end up in a statement. */
const SHORTENED = /^0x[0-9A-F]*… \(\d+ bytes\)$/

function literal(value: string | null, column: Column, kind: Kind): string {
  if (value === null) return 'NULL'
  if (SHORTENED.test(value)) throw new Error(`${column.name} has a binary value of which the table holds only the beginning.`)
  if (column.numeric && /^-?\d+(\.\d+)?(e[+-]?\d+)?$/i.test(value)) return value
  const bytes = /^0x((?:[0-9A-F]{2})*)$/.exec(value)?.[1]
  if (bytes !== undefined) {
    if (kind === 'mysql' && /blob|binary|bit|geometry/.test(column.type)) return bytes ? value : "''"
    if (kind === 'oracle' && /RAW|BLOB/i.test(column.type)) return `HEXTORAW('${bytes}')`
    // SQLite has no types of columns to tell bytes from a text that looks the same
    if (kind === 'sqlite') return `x'${bytes}'`
  }
  if (kind === 'oracle' && /^(DATE|TIMESTAMP)/i.test(column.type)) return `TIMESTAMP '${value}'`
  const text = kind === 'mysql' ? value.replaceAll('\\', '\\\\') : value
  return `'${text.replaceAll("'", "''")}'`
}

/** One INSERT for each row, which every database understands. */
export function inserts(path: string[], columns: Column[], rows: Row[], kind: Kind): string {
  const table = path.length ? path.map(part => written(part, kind)).join('.') : quoted('table_name', kind)
  const names = columns.map(column => written(column.name, kind)).join(', ')
  return rows.map(row => `INSERT INTO ${table} (${names}) VALUES (${row.map((value, i) => literal(value, columns[i], kind)).join(', ')});\n`).join('')
}
