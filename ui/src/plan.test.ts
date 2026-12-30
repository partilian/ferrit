import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { PlanNode } from './api.ts'
import { misjudged, own } from './plan.ts'

const node = (more: Partial<PlanNode>): PlanNode => ({ title: '', rows: null, cost: null, actual_rows: null, ms: null, notes: [], children: [], ...more })

test('what a step takes by itself', () => {
  assert.equal(own(node({ ms: 10, children: [node({ ms: 4 }), node({ ms: 5 }), node({})] }), 'ms'), 1)
  // Steps that run at the same time add up to more than the whole
  assert.equal(own(node({ cost: 3, children: [node({ cost: 5 })] }), 'cost'), 0)
  assert.equal(own(node({}), 'cost'), null)
})

test('wrong expectations', () => {
  assert.equal(misjudged(node({ rows: 10, actual_rows: 5000 })), '500 times more rows than expected')
  assert.equal(misjudged(node({ rows: 5000, actual_rows: 0 })), '5,000 times fewer rows than expected')
  assert.equal(misjudged(node({ rows: 1, actual_rows: 20 })), '')
  assert.equal(misjudged(node({ rows: 1000 })), '')
})
