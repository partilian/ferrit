// The parts of a comparison that need no window: texts without the name of their schema,
// their differences by lines, and a script that brings one schema closer to the other.

import type { Kind, ObjectKind } from './api'
import { quoted } from './names.ts'

export interface Entry {
  kind: ObjectKind
  name: string
  /** `undefined`: the object is only on the other side. */
  left?: string
  right?: string
  error?: string
}
export type State = 'left' | 'right' | 'different' | 'same' | 'error'
export interface Line { sign: ' ' | '-' | '+'; text: string }

const escape = (text: string) => text.replace(/[\\^$.*+?()[\]{}|]/g, '\\$&')

/** Writes another schema, or none, where a text names this one. Finds it in texts too, as in nextval('a.b'). */
export function withSchema(text: string, schema: string, next: string | null, kind: Kind): string {
  if (!schema) return text
  const plain = /^\w+$/.test(schema) ? `|${escape(schema)}` : ''
  const pattern = new RegExp(`(^|[^\\w$"\`.])(?:${escape(quoted(schema, kind))}${plain})\\s*\\.(?=\\s*["\`\\w])`, 'g')
  return text.replace(pattern, (_, before: string) => before + (next === null ? '' : `${quoted(next, kind)}.`))
}

/** Leaves out what differs between two databases although nobody has changed it. */
export function comparable(text: string, schema: string, kind: Kind): string {
  let result = withSchema(text, schema, null, kind)
  if (kind === 'mysql') result = result.replace(/ AUTO_INCREMENT=\d+/g, '').replace(/ DEFINER=(`[^`]*`|\S+?)@(`[^`]*`|\S+)/g, '')
  if (kind === 'oracle') {
    result = result.replace(/\s*\b(SEGMENT CREATION (IMMEDIATE|DEFERRED)|PCT(FREE|USED) \d+|(INI|MAX)TRANS \d+|COMPUTE STATISTICS|(NO)?LOGGING|STORAGE\s*\([^)]*\)|TABLESPACE "[^"]+")/g, '')
      .replace(/^(\s*CREATE SEQUENCE .*?) START WITH \d+/gm, '$1')
  }
  return result.split('\n').map(line => line.trimEnd()).join('\n').trim()
}

export function stateOf(entry: Entry): State {
  if (entry.error !== undefined) return 'error'
  if (entry.right === undefined) return 'left'
  if (entry.left === undefined) return 'right'
  return entry.left === entry.right ? 'same' : 'different'
}

/** More comparisons of lines than this would hold up the window. */
const MOST = 4_000_000

export function diffLines(left: string, right: string): Line[] {
  const [a, b] = [left.split('\n'), right.split('\n')]
  let start = 0
  while (start < a.length && start < b.length && a[start] === b[start]) start++
  let end = 0
  while (end < a.length - start && end < b.length - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++
  const [x, y] = [a.slice(start, a.length - end), b.slice(start, b.length - end)]
  const line = (sign: Line['sign']) => (text: string): Line => ({ sign, text })
  const middle: Line[] = []
  if (x.length * y.length > MOST) middle.push(...x.map(line('-')), ...y.map(line('+')))
  else {
    // The length of the longest common part of the rests from i and j
    const width = y.length + 1
    const common = new Uint32Array((x.length + 1) * width)
    for (let i = x.length - 1; i >= 0; i--) {
      for (let j = y.length - 1; j >= 0; j--) {
        common[i * width + j] = x[i] === y[j] ? common[(i + 1) * width + j + 1] + 1 : Math.max(common[(i + 1) * width + j], common[i * width + j + 1])
      }
    }
    let [i, j] = [0, 0]
    while (i < x.length || j < y.length) {
      if (i < x.length && j < y.length && x[i] === y[j]) { middle.push(line(' ')(x[i])); i++; j++ }
      else if (i < x.length && (j === y.length || common[(i + 1) * width + j] >= common[i * width + j + 1])) middle.push(line('-')(x[i++]))
      else middle.push(line('+')(y[j++]))
    }
  }
  return [...a.slice(0, start).map(line(' ')), ...middle, ...(end ? a.slice(a.length - end) : []).map(line(' '))]
}

const ORDER: ObjectKind[] = ['sequence', 'function', 'table', 'view', 'procedure', 'package', 'index']
const bare = (name: string) => name.replace(/\(.*$/s, '')

/** Those that others name come first, as far as that is possible. */
export function sortByUse<T extends { kind: ObjectKind; name: string; text: string }>(items: T[]): T[] {
  const rest = [...items].sort((a, b) => ORDER.indexOf(a.kind) - ORDER.indexOf(b.kind) || a.name.localeCompare(b.name))
  const words = new Map(rest.map(item => [item, new Set(item.text.match(/"[^"\n]*"|`[^`\n]*`|[\p{L}_][\p{L}\p{N}_$#]*/gu)?.map(word => word.replace(/^["`]|["`]$/g, '')))]))
  const sorted: T[] = []
  while (rest.length) {
    const free = rest.findIndex(item => !rest.some(other => other !== item && bare(other.name) !== bare(item.name) && words.get(item)!.has(bare(other.name))))
    sorted.push(...rest.splice(Math.max(free, 0), 1))
  }
  return sorted
}

/**
 * Statements that create what is missing on the right and replace code that differs.
 * Tables that differ and objects that are only on the right are named in comments:
 * changing or dropping them could lose data. `raw` has the definitions of the left side.
 */
export function script(entries: Entry[], raw: Map<Entry, string>, from: string, to: string, kind: Kind): string {
  const items: { kind: ObjectKind; name: string; text: string }[] = []
  const late: string[] = []
  const remarks: string[] = []
  for (const entry of entries) {
    const state = stateOf(entry)
    const text = raw.get(entry)
    const what = `${entry.kind} ${entry.name.replace(/\s+/g, ' ')}`
    if (state === 'right') remarks.push(`-- Only on the right side, not dropped: ${what}`)
    if (state === 'error') remarks.push(`-- Could not be compared: ${what}`)
    if (state !== 'left' && state !== 'different' || text === undefined) continue
    if (state === 'different' && !/^\s*CREATE OR REPLACE\b/i.test(text)) {
      remarks.push(`-- Differs, to be changed by hand: ${what}`)
      continue
    }
    // A sequence can belong to a column only when the table is there
    const lines = withSchema(text, from, to, kind).split('\n')
    late.push(...lines.filter(line => /^ALTER SEQUENCE .* OWNED BY /.test(line)))
    items.push({ kind: entry.kind, name: entry.name, text: lines.filter(line => !/^ALTER SEQUENCE .* OWNED BY |^-- Put together from the catalog/.test(line)).join('\n').trim() })
  }
  return [
    '-- Creates what is missing on the right side and replaces code that differs.\n-- Read it before you run it.',
    ...(remarks.length ? [remarks.join('\n')] : []),
    // Code may name tables that come later
    ...(kind === 'postgres' && items.length ? ['SET check_function_bodies = off;'] : []),
    ...sortByUse(items).map(item => item.text), ...(late.length ? [late.join('\n')] : []),
  ].join('\n\n') + '\n'
}
