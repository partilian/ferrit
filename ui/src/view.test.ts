import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { Column, Row } from './api.ts'
import { addOnly, apply, emptyView, inserts, nextSort } from './view.ts'

const columns: Column[] = [{ name: 'id', type: 'int', numeric: true }, { name: 'Name', type: 'text', numeric: false }]
const rows: Row[] = [['10', 'beta'], ['9', null], [null, 'Alpha'], ['NaN', 'gamma'], ['-1.5', 'beta']]
const ids = (list: Row[]) => list.map(row => row[0])

test('sorting', () => {
  const sort = (column: number, down: boolean) => ids(apply(rows, columns, { ...emptyView(), sort: { column, down } }))
  assert.deepEqual(sort(0, false), ['-1.5', '9', '10', 'NaN', null])
  assert.deepEqual(sort(0, true), ['10', '9', '-1.5', 'NaN', null])
  assert.deepEqual(sort(1, false), [null, '10', '-1.5', 'NaN', '9'])
  assert.equal(apply(rows, columns, emptyView()), rows)
  assert.deepEqual(ids(rows), ['10', '9', null, 'NaN', '-1.5'])
  let state = nextSort(null, 1)
  assert.deepEqual(state, { column: 1, down: false })
  state = nextSort(state, 1)
  assert.deepEqual(state, { column: 1, down: true })
  assert.equal(nextSort(state, 1), null)
})

test('filtering', () => {
  assert.deepEqual(ids(apply(rows, columns, { ...emptyView(), text: ' BET ' })), ['10', '-1.5'])
  assert.deepEqual(ids(apply(rows, columns, { ...emptyView(), only: [{ column: 1, value: null, not: false }] })), ['9'])
  let only = addOnly([], { column: 1, value: 'beta', not: true })
  only = addOnly(only, { column: 1, value: null, not: true })
  assert.deepEqual(ids(apply(rows, columns, { ...emptyView(), only })), [null, 'NaN'])
  assert.deepEqual(addOnly(only, { column: 1, value: 'x', not: false }), [{ column: 1, value: 'x', not: false }])
})

test('statements', () => {
  assert.equal(inserts(['shop', 'orders'], columns, [['1', "it's"], ['NaN', null]], 'postgres'),
    `INSERT INTO shop.orders (id, "Name") VALUES (1, 'it''s');\nINSERT INTO shop.orders (id, "Name") VALUES ('NaN', NULL);\n`)
  assert.match(inserts([], columns, [['1', 'a\\b']], 'mysql'), /`table_name` \(id, Name\) VALUES \(1, 'a\\\\b'\)/)
  const raw = (type: string): Column[] => [{ name: 'B', type, numeric: false }]
  assert.match(inserts(['T'], raw('BLOB'), [['0x00FF']], 'oracle'), /HEXTORAW\('00FF'\)/)
  assert.match(inserts(['t'], raw(''), [['0x00FF']], 'sqlite'), /x'00FF'/)
  assert.match(inserts(['t'], raw('varchar'), [['0x00FF']], 'mysql'), /'0x00FF'/)
  assert.throws(() => inserts(['t'], raw('blob'), [['0xAB… (900 bytes)']], 'mysql'), /only the beginning/)
})
