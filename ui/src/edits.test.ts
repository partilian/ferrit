import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { Column, EditTarget, Row } from './api.ts'
import { type Changes, count, note, obstacle, statements } from './edits.ts'

const table = (name: string, more = {}) => ({ name, type: 'x', nullable: true, primary_key: false, computed: false, ...more })
const target: EditTarget = { schema: 'sales', table: 'Orders', columns: [table('id', { primary_key: true }), table('note'), table('total'), null, table('sum', { computed: true })] }
const columns: Column[] = [{ name: 'id', type: 'int4', numeric: true }, { name: 'note', type: 'text', numeric: false }, { name: 't', type: 'numeric', numeric: true }, { name: 'f', type: '', numeric: false }, { name: 'sum', type: '', numeric: true }]

test('changes come and go', () => {
  const changes: Changes = new Map(), row: Row = ['7', null, '1.50', 'x', '1']
  note(changes, row, 1, 'a')
  note(changes, row, 2, '2')
  assert.equal(count(changes), 2)
  note(changes, row, 1, null)
  note(changes, row, 2, '1.50')
  assert.equal(changes.size, 0)
})

test('an UPDATE for each row', () => {
  const row: Row = ['7', "it's", '1.50', 'x', '1']
  const changes: Changes = new Map([[row, new Map<number, string | null>([[1, 'a\\b'], [2, null]])]])
  const [edit] = statements(target, columns, changes, 'postgres')
  assert.equal(edit.update, `UPDATE sales."Orders" SET note = E'a\\\\b', total = NULL WHERE id = 7 AND note = 'it''s' AND total = 1.50`)
  assert.equal(edit.read, 'SELECT id, note, total, sum FROM sales."Orders" WHERE id = 7')
  assert.deepEqual(edit.columns, [0, 1, 2, 4])
  assert.match(statements(target, columns, changes, 'mysql')[0].update, /^UPDATE sales\.Orders SET note = 'a\\\\b'/)
  assert.match(statements({ ...target, schema: '' }, columns, changes, 'sqlite')[0].update, /^UPDATE Orders SET note = 'a\\b', total = NULL WHERE id = 7 AND CAST\(note AS TEXT\) = 'it''s' AND total = 1\.50$/)
})

test('keys, NULL and types that cannot be compared', () => {
  const row: Row = ['7', null, '0.1', 'x', '1']
  const update = (type: string, column: number, value: string, kind: 'postgres' | 'mysql') =>
    statements(target, columns.map((c, i) => i === column ? { ...c, type } : c), new Map([[row, new Map([[column, value]])]]), kind)[0]
  assert.match(update('text', 1, 'x', 'postgres').update, /AND note IS NULL$/)
  assert.match(update('float4', 2, '5', 'postgres').update, /SET total = 5 WHERE id = 7 AND total = '0\.1'$/)
  assert.match(update('json', 2, '{}', 'postgres').update, /AND total::text = '0\.1'$/)
  assert.match(update('float', 2, '5', 'mysql').update, /WHERE id = 7$/)
  const key = update('int4', 0, '8', 'postgres')
  assert.ok(key.update.endsWith('SET id = 8 WHERE id = 7') && key.read.endsWith('WHERE id = 8'))
})

test('what cannot be changed', () => {
  const row: Row = ['7', 'a', '1', 'x', '1']
  const why = (i: number, r = row, kind: 'postgres' | 'sqlite' = 'postgres') => obstacle(target, columns, r, i, kind)
  assert.equal(why(1), null)
  assert.match(why(3)!, /by the query/)
  assert.match(why(4)!, /by the database/)
  assert.match(why(1, [null, 'a', '1', 'x', '1'])!, /no primary key/)
  assert.match(why(1, ['7', '0xAB… (900 bytes)', '1', 'x', '1'], 'sqlite')!, /Binary/)
  assert.match(obstacle({ ...target, columns: [...target.columns, table('note')] }, [...columns, columns[1]], [...row, 'a'], 1, 'postgres')!, /more than once/)
})
