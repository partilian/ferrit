// Finds out which tables a statement uses. Works on unfinished statements, which
// is what an editor has while somebody types.

import type { Kind } from './api'

const RESERVED = new Set(('all and any as asc between by case check column create default delete desc distinct drop else end exists for from grant group having in '
  + 'index insert into is join like limit not null on or order primary select set table then to union unique update user using values view when where with ').split(' '))

const MYSQL_RESERVED = new Set('key keys index condition groups rank system range read write interval call schema database'.split(' '))

export const quoted = (name: string, kind: Kind) => kind === 'mysql' ? `\`${name.replaceAll('`', '``')}\`` : `"${name.replaceAll('"', '""')}"`

/** A name as it must be written in a statement. */
export function written(name: string, kind: Kind): string {
  const plain = { mysql: /^[A-Za-z_][A-Za-z0-9_$]*$/, oracle: /^[A-Z][A-Z0-9_$#]*$/, postgres: /^[a-z_][a-z0-9_$]*$/, sqlite: /^[A-Za-z_][A-Za-z0-9_]*$/ }[kind]
  return plain.test(name) && !RESERVED.has(name.toLowerCase()) && !(kind === 'mysql' && MYSQL_RESERVED.has(name.toLowerCase())) ? name : quoted(name, kind)
}

export interface Reference { path: string[]; alias: string | null }
export interface Names {
  tables: Reference[]
  /** Names defined with WITH. */
  local: string[]
}

type Token = { kind: 'word' | 'quoted' | 'sign' | 'skip'; text: string; from: number; to: number }

const TOKENS = /--[^\n]*|\/\*[\s\S]*?(?:\*\/|$)|'(?:[^']|'')*(?:'|$)|\$(\w*)\$[\s\S]*?(?:\$\1\$|$)|"[^"]*(?:"|$)|[\p{L}_][\p{L}\p{N}_$#]*|\d+(?:\.\d+)?|\S/gu
// MySQL has other quotes, comments with # and a backslash in texts
const MYSQL_TOKENS = /--(?=\s|$)[^\n]*|#[^\n]*|\/\*[\s\S]*?(?:\*\/|$)|'(?:[^'\\]|\\[\s\S]|'')*(?:'|$)|"(?:[^"\\]|\\[\s\S]|"")*(?:"|$)|`[^`]*(?:`|$)|[\p{L}_][\p{L}\p{N}_$]*|\d+(?:\.\d+)?|\S/gu
const NO_ALIAS = new Set(('where on join left right inner full cross natural using set group order having limit union values select returning fetch '
  + 'offset for window except intersect minus when then lateral outer connect start partition default from into and or not as with update delete insert').split(' '))
const ENDS_FROM = new Set('where group order having limit union except intersect minus select set values returning fetch offset window connect start'.split(' '))

function tokens(sql: string, dialect: Kind): Token[] {
  const mysql = dialect === 'mysql'
  return [...sql.matchAll(mysql ? MYSQL_TOKENS : TOKENS)].map(match => {
    const text = match[0]
    const kind = text.startsWith('--') || text.startsWith('/*') || text[0] === "'" || (mysql ? /^["#]/ : /^\$\w*\$/).test(text) ? 'skip'
      : /^["`]/.test(text) && text.length > 1 ? 'quoted' : /^[\p{L}_]/u.test(text) ? 'word' : 'sign'
    return { kind, text, from: match.index, to: match.index + text.length }
  })
}

const name = (token: Token) => token.kind === 'quoted' ? token.text.slice(1).replace(/["`]$/, '') : token.text

/** Whether a position is inside a text or a comment, where nothing should be completed. */
export function inText(sql: string, at: number, kind: Kind): boolean {
  return tokens(sql, kind).some(t => t.kind === 'skip' && t.from < at && (at < t.to || at === t.to && (/^(--|#)/.test(t.text) || !/(\*\/|'|"|\$)$/.test(t.text) || t.text === "'")))
}

export function namesAt(sql: string, at: number, kind: Kind): Names {
  const all = tokens(sql, kind).filter(t => t.kind !== 'skip')
  const start = all.findLastIndex(t => t.text === ';' && t.to <= at) + 1
  const after = all.findIndex((t, i) => i >= start && t.text === ';' && t.from >= at)
  const list = all.slice(start, after < 0 ? undefined : after)

  const names: Names = { tables: [], local: [] }
  const inFrom = [false]
  let expected = false
  for (let i = 0; i < list.length; i++) {
    const token = list[i]
    const word = token.kind === 'word' ? token.text.toLowerCase() : ''
    if (expected && (token.kind === 'quoted' || token.kind === 'word' && !NO_ALIAS.has(word) && word !== 'only')) {
      const path = [name(token)]
      while (list[i + 1]?.text === '.' && list[i + 2] && list[i + 2].kind !== 'sign') { path.push(name(list[i + 2])); i += 2 }
      if (list[i + 1]?.text === '.') i++
      if (list[i + 1]?.text.toLowerCase() === 'as') i++
      const next = list[i + 1]
      let alias = null
      if (next && (next.kind === 'quoted' || next.kind === 'word' && !NO_ALIAS.has(next.text.toLowerCase()))) { alias = name(next); i++ }
      names.tables.push({ path, alias })
      expected = false
      continue
    }
    if (token.text === '(') { inFrom.push(false); if (expected) expected = false }
    else if (token.text === ')') { if (inFrom.length > 1) inFrom.pop() }
    else if (token.text === ',') expected = inFrom[inFrom.length - 1]
    else if (word === 'from' || word === 'join' || word === 'using') { inFrom[inFrom.length - 1] = true; expected = true }
    else if (word === 'update' || word === 'into') expected = true
    else if (ENDS_FROM.has(word)) { inFrom[inFrom.length - 1] = false; expected = false }
    else if (word && list[i + 1]?.text.toLowerCase() === 'as' && list[i + 2]?.text === '(' && list[0].text.toLowerCase() === 'with') names.local.push(token.text)
  }
  return names
}
