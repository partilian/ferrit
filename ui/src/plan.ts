import type { Plan, PlanNode } from './api'
import { el } from './dom.ts'

export interface PlanActions {
  /** Missing if the database cannot do it. */
  measure?: () => void
}

const count = (value: number) => value.toLocaleString('en-US', { maximumFractionDigits: value < 10 ? 2 : 0 })
const time = (ms: number) => ms < 1 ? `${ms.toFixed(3)} ms` : ms < 1000 ? `${ms.toFixed(1)} ms` : `${(ms / 1000).toFixed(2)} s`

/** What a step takes by itself: its time or, without one, its cost. */
export function own(node: PlanNode, value: 'ms' | 'cost'): number | null {
  const whole = node[value]
  if (whole === null) return null
  return Math.max(0, whole - node.children.reduce((sum, child) => sum + (child[value] ?? 0), 0))
}

/** How far the expected number of rows is off, if it matters. */
export function misjudged({ rows, actual_rows: actual }: PlanNode): string {
  if (rows === null || actual === null) return ''
  const [more, less] = [Math.max(rows, actual, 1), Math.max(Math.min(rows, actual), 1)]
  if (more < 100 || more / less < 10) return ''
  return `${count(Math.round(more / less))} times ${actual > rows ? 'more' : 'fewer'} rows than expected`
}

let asText = false

export function drawPlan(box: HTMLElement, plan: Plan | null, sql: string, actions: PlanActions) {
  if (!plan) {
    box.replaceChildren(el('p', { className: 'empty' }, 'Plan shows how the database is going to run the statement under the cursor.'))
    return
  }
  const value = plan.measured && plan.nodes.some(n => n.ms !== null) ? 'ms' : 'cost'
  const all: PlanNode[] = []
  const collect = (nodes: PlanNode[]) => { for (const node of nodes) { all.push(node); collect(node.children) } }
  collect(plan.nodes)
  const total = all.reduce((sum, node) => sum + (own(node, value) ?? 0), 0)
  const costs = all.some(n => n[value] !== null)
  const rows = all.some(n => n.rows !== null)

  const switcher = el('button', { type: 'button', onclick: () => { asText = !asText; drawPlan(box, plan, sql, actions) } }, asText ? 'Show tree' : 'Show text')
  const head = el('div', { className: 'plan-head' },
    el('code', { title: sql }, sql.replace(/\s+/g, ' ').slice(0, 200)),
    ...plan.notes.map(([name, value]) => el('span', {}, `${name}: ${value}`)),
    ...(actions.measure ? [el('button', { type: 'button', title: 'Runs the statement, shows the real rows and times, and rolls changes back', onclick: actions.measure }, plan.measured ? 'Measure again' : 'Run and measure')] : []),
    switcher)
  if (asText) return box.replaceChildren(head, el('pre', { className: 'plan-text' }, plan.text))

  const columns = ['Step', ...(rows ? ['Expected rows'] : []), ...(plan.measured ? ['Rows'] : []), ...(costs ? [value === 'ms' ? 'Own time' : 'Own cost'] : [])]
  const body = el('tbody')
  const add = (node: PlanNode, level: number) => {
    const share = total ? (own(node, value) ?? 0) / total : 0
    const wrong = misjudged(node)
    const notes = el('tr', { className: 'plan-notes', hidden: true }, el('td', { colSpan: columns.length, style: `--level:${level}` },
      el('dl', {}, ...[...(node.cost !== null ? [['Cost with the steps below', count(node.cost)]] : []), ...(node.ms !== null ? [['Time with the steps below', time(node.ms)]] : []), ...node.notes]
        .flatMap(([name, text]) => [el('dt', {}, name), el('dd', {}, text)]))))
    const some = notes.querySelector('dt') !== null
    const toggle = () => { notes.hidden = !notes.hidden; line.setAttribute('aria-expanded', String(!notes.hidden)) }
    const line = el('tr', {
      className: `plan-step${plan.measured && node.ms === 0 && node.actual_rows === 0 ? ' never' : ''}`, tabIndex: 0,
      ...(some ? { 'aria-expanded': 'false', onclick: () => { if (!getSelection()?.toString()) toggle() }, onkeydown: (e: Event) => { if ((e as KeyboardEvent).key === 'Enter') toggle() } } : {}),
    }, el('td', { style: `--level:${level}` }, el('i', { className: 'arrow' }), node.title, ...(wrong ? [el('small', {}, wrong)] : [])))
    if (rows) line.append(el('td', { className: 'number' }, node.rows === null ? '' : count(node.rows)))
    if (plan.measured) line.append(el('td', { className: 'number' }, node.actual_rows === null ? '' : count(node.actual_rows)))
    if (costs) {
      const mine = own(node, value)
      line.append(el('td', { className: `number share${share >= .3 ? ' much' : ''}`, style: `--share:${(share * 100).toFixed(1)}%` },
        mine === null ? '' : `${value === 'ms' ? time(mine) : count(mine)}, ${Math.round(share * 100)}%`))
    }
    body.append(line, notes)
    for (const child of node.children) add(child, level + 1)
  }
  for (const node of plan.nodes) add(node, 0)
  box.replaceChildren(head, el('table', { className: 'plan-table' }, el('thead', {}, el('tr', {}, ...columns.map((name, i) => el('th', { scope: 'col', className: i ? 'number' : '' }, name)))), body))
}
