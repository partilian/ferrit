import { type Completion, type CompletionContext, type CompletionResult, autocompletion, closeBrackets, closeCompletion, closeBracketsKeymap, snippet, snippetCompletion, completionKeymap } from '@codemirror/autocomplete'
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands'
import { MySQL, PLSQL, PostgreSQL, SQLite, keywordCompletionSource, sql } from '@codemirror/lang-sql'
import { HighlightStyle, bracketMatching, indentOnInput, syntaxHighlighting } from '@codemirror/language'
import { highlightSelectionMatches, searchKeymap } from '@codemirror/search'
import { EditorState } from '@codemirror/state'
import { EditorView, drawSelection, highlightActiveLine, highlightActiveLineGutter, keymap, lineNumbers, placeholder } from '@codemirror/view'
import { tags } from '@lezer/highlight'
import type { Kind, Snippet, Table } from './api'
import { el } from './dom'
import { inText, namesAt, written } from './names'

const colors = HighlightStyle.define([
  { tag: tags.keyword, color: 'var(--code-word)', fontWeight: '600' },
  { tag: [tags.typeName, tags.standard(tags.name)], color: 'var(--code-type)' },
  { tag: [tags.string, tags.special(tags.string)], color: 'var(--code-text)' },
  { tag: [tags.number, tags.bool, tags.null], color: 'var(--code-number)' },
  { tag: tags.comment, color: 'var(--quiet)', fontStyle: 'italic' },
])

const dialects = { mysql: MySQL, oracle: PLSQL, postgres: PostgreSQL, sqlite: SQLite }

/** What the completion knows about the database of the shown tab. */
export interface Catalog {
  kind: Kind
  schemas: string[]
  /** Without those the user has hidden. */
  shown: string[]
  /** Unknown until the server has answered; then without a request. */
  tables(schema?: string): Promise<Table[]>
}

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase()

export async function complete(context: Pick<CompletionContext, 'pos' | 'explicit'> & { text: string }, catalog: Catalog): Promise<CompletionResult | null> {
  const { pos, text } = context
  const pattern = catalog.kind === 'mysql' ? /((?:(?:`[^`\n]*`|[\p{L}_][\p{L}\p{N}_$]*)\s*\.\s*)*)(`?)([\p{L}\p{N}_$]*)$/u
    : /((?:(?:"[^"\n]*"|[\p{L}_][\p{L}\p{N}_$#]*)\s*\.\s*)*)("?)([\p{L}\p{N}_$#]*)$/u
  const found = pattern.exec(text.slice(Math.max(0, pos - 400), pos))!
  const [, before, quote, last] = found
  if (!before && !last && !quote && !context.explicit || !before && /^\d/.test(last) || inText(text, pos, catalog.kind)) return null
  const path = [...before.matchAll(/["`]([^"`]*)["`]|([^\s."`]+)/g)].map(match => match[1] ?? match[2])
  const option = (name: string, type: string, detail: string, boost = 0): Completion =>
    ({ label: name, type, detail, boost, apply: quote ? name : written(name, catalog.kind) })
  const names = namesAt(text, pos, catalog.kind)
  const load = async (path: string[]): Promise<Table | undefined> => {
    const schema = path.length > 1 ? catalog.schemas.find(s => same(s, path.at(-2)!)) : undefined
    if (path.length > 1 && !schema) return undefined
    return (await catalog.tables(schema)).find(t => same(t.name, path.at(-1)!))
  }
  const options: Completion[] = []
  if (path.length) {
    const reference = path.length === 1 ? names.tables.find(t => same(t.alias ?? t.path.at(-1)!, path[0])) : undefined
    const table = await load(reference?.path ?? path)
    for (const [name, type] of table?.columns ?? []) options.push(option(name, 'property', type.toLowerCase()))
    const schema = path.length === 1 ? catalog.schemas.find(s => same(s, path[0])) : undefined
    if (schema && !table) for (const { name } of await catalog.tables(schema)) options.push(option(name, 'class', ''))
  } else {
    const tables = await Promise.all(names.tables.map(async t => ({ alias: t.alias ?? t.path.at(-1)!, table: await load(t.path) })))
    const uses = new Map<string, number>()
    for (const { table } of tables) for (const [name] of table?.columns ?? []) uses.set(name, (uses.get(name) ?? 0) + 1)
    for (const { alias, table } of tables) {
      for (const [name, type] of table?.columns ?? []) {
        const one = option(name, 'property', `${type.toLowerCase()}, ${alias}`, 3)
        // Which of the tables is meant has to be written
        if (uses.get(name)! > 1 && !quote) { one.label = `${alias}.${name}`; one.apply = `${written(alias, catalog.kind)}.${written(name, catalog.kind)}` }
        options.push(one)
      }
      if (!quote) options.push({ label: alias, type: 'variable', detail: 'in this statement', boost: 2, apply: table && same(alias, table.name) ? written(table.name, catalog.kind) : alias })
    }
    for (const name of names.local) options.push({ label: name, type: 'variable', detail: 'in this statement', boost: 2 })
    const seen = new Set(options.map(o => o.label))
    for (const { name } of await catalog.tables()) if (!seen.has(name)) options.push(option(name, 'class', 'table', 1))
    for (const name of catalog.shown) options.push(option(name, 'namespace', 'schema'))
  }
  if (!options.length) return null
  return { from: pos - last.length, options, validFor: /^[\p{L}\p{N}_$#]*$/u }
}

export class Editor {
  readonly view: EditorView
  /** Set while a tab is shown. */
  catalog: Catalog | null = null
  snippets: Snippet[] = []
  /** The keys that run a statement, or an empty text. */
  runKeys = ''

  constructor(parent: HTMLElement, private changed: () => void) {
    this.view = new EditorView({ parent, state: this.create('', 'postgres') })
  }

  private get hint() { return `Write SQL here. ${this.runKeys || '"Run"'} runs the statement under the cursor.` }

  create(text: string, kind: Kind) {
    const words = keywordCompletionSource(dialects[kind])
    const sources = [
      (context: CompletionContext) => this.catalog
        && complete({ pos: context.pos, explicit: context.explicit, text: context.state.doc.toString() }, this.catalog).catch(() => null)
          // The server may answer when somebody is already elsewhere
          .then(result => this.view.hasFocus ? result : null),
      // After a dot only names make sense
      (context: CompletionContext) => context.matchBefore(/\.\s*[\w$#]*$/) ? null : words(context),
      (context: CompletionContext) => {
        const word = context.matchBefore(/[\p{L}\p{N}_]+$/u)
        if (!word || !this.snippets.length || /[.$@:]/.test(context.state.sliceDoc(word.from - 1, word.from)) || inText(context.state.doc.toString(), context.pos, kind)) return null
        const options = this.snippets.map(({ name, text }) => snippetCompletion(text, { label: name, type: 'text', detail: text.replace(/[$#]\{([^{}]*)\}/g, '$1').replace(/\s+/g, ' ').slice(0, 60) }))
        return { from: word.from, options, validFor: /^[\p{L}\p{N}_]*$/u }
      },
    ]
    return EditorState.create({
      doc: text,
      extensions: [
        // For places with the same name in a snippet, which are filled in together
        EditorState.allowMultipleSelections.of(true),
        lineNumbers(), highlightActiveLineGutter(), highlightActiveLine(), history(), drawSelection(),
        indentOnInput(), bracketMatching(), closeBrackets(), autocompletion({ icons: false, override: sources }), highlightSelectionMatches(),
        syntaxHighlighting(colors),
        placeholder(() => el('span', {}, this.hint)),
        sql({ dialect: dialects[kind] }),
        keymap.of([...closeBracketsKeymap, ...defaultKeymap.filter(k => k.key !== 'Mod-Enter'), ...searchKeymap, ...historyKeymap, ...completionKeymap, indentWithTab]),
        EditorView.contentAttributes.of(() => ({ 'aria-label': 'SQL editor', 'aria-placeholder': this.hint })),
        EditorView.updateListener.of(update => { if (update.docChanged) this.changed() }),
      ],
    })
  }

  /** Adds a statement at the end, so that nothing gets lost. */
  append(text: string) {
    const doc = this.view.state.doc
    const before = doc.toString().trim() ? '\n\n' : ''
    const at = doc.length + before.length
    this.view.dispatch({ changes: { from: doc.length, insert: before + text }, selection: { anchor: at }, scrollIntoView: true })
    this.view.focus()
  }

  /** For the moment a statement runs, when nobody wants suggestions any more. */
  closeSuggestions() { closeCompletion(this.view) }

  /** Puts a snippet at the cursor. Tab goes from one place to fill in to the next. */
  insertSnippet(text: string) {
    const { from, to } = this.selection
    this.view.focus()
    snippet(text)(this.view, null, from, to)
  }

  /** Puts a text at the cursor. */
  insert(text: string) {
    this.view.dispatch(this.view.state.replaceSelection(text))
    this.view.focus()
  }

  select(from: number, to: number) {
    this.view.dispatch({ selection: { anchor: from, head: to }, scrollIntoView: true })
  }

  /** CodeMirror counts a line break as one, whatever the file had, and so does this text. */
  get text() { return this.view.state.doc.toString() }
  get selection() { return this.view.state.selection.main }
}
