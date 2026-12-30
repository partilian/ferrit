import type { Kind, Statement } from './api'

const LANGUAGES = { mysql: 'mysql', oracle: 'plsql', postgres: 'postgresql', sqlite: 'sqlite' } as const
const letters = (sql: string) => sql.replace(/\s+/g, '')

/**
 * New texts for statements. Leaves out those that are fine already, blocks of code
 * with semicolons inside, and any that would change in more than spaces.
 */
export async function format(statements: Statement[], kind: Kind): Promise<{ changes: { from: number; to: number; insert: string }[]; skipped: number }> {
  const { format } = await import('sql-formatter')
  const changes = []
  let skipped = 0
  for (const { start, end, sql } of statements) {
    let insert
    try {
      insert = sql.includes(';') && /;\s*(\S|$)/.test(sql.replace(/'(?:[^']|'')*'|--[^\n]*/g, '')) ? null
        : format(sql, { language: LANGUAGES[kind], keywordCase: 'preserve', tabWidth: 2 })
    } catch { insert = null }
    if (insert === null || letters(insert) !== letters(sql)) skipped++
    else if (insert !== sql) changes.push({ from: start, to: end, insert })
  }
  return { changes, skipped }
}
