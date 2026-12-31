import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { Column, EditTarget, Row } from './api.ts'
import { type Changes, type Edits, copyOf, count, emptyEdits, forget, note, obstacle, remove, steps } from './edits.ts'

const changed = (changes: Changes): Edits => ({ ...emptyEdits(), changes })

const table = (name: string, more = {}) => ({ name, type: 'x', nullable: true, primary_key: false, computed: false, ...more })
const target: EditTarget = { schema: 'sales', table: 'Orders', columns: [table('id', { primary_key: true }), table('note'), table('total'), null, table('sum', { computed: true })] }
const columns: Column[] = [{ name: 'id', type: 'int4', numeric: true }, { name: 'note', type: 'text', numeric: false }, { name: 't', type: 'numeric', numeric: true }, { name: 'f', type: '', numeric: false }, { name: 'sum', type: '', numeric: true }]

test('changes come and go', () => {
  const edits = emptyEdits(), row: Row = ['7', null, '1.50', 'x', '1']
  note(edits, row, 1, 'a')
  note(edits, row, 2, '2')
  assert.equal(count(edits).all, 2)
  note(edits, row, 1, null)
  note(edits, row, 2, '1.50')
  assert.equal(edits.changes.size, 0)
})

test('an UPDATE for each row', () => {
  const row: Row = ['7', "it's", '1.50', 'x', '1']
  const changes: Changes = new Map([[row, new Map<number, string | null>([[1, 'a\\b'], [2, null]])]])
  const [edit] = steps(target, columns, changed(changes), 'postgres')
  assert.equal(edit.sql, `UPDATE sales."Orders" SET note = E'a\\\\b', total = NULL WHERE id = 7 AND note = 'it''s' AND total = 1.50`)
  assert.equal(edit.read, 'SELECT id, note, total, sum FROM sales."Orders" WHERE id = 7')
  assert.deepEqual(edit.columns, [0, 1, 2, 4])
  assert.match(steps(target, columns, changed(changes), 'mysql')[0].sql, /^UPDATE sales\.Orders SET note = 'a\\\\b'/)
  assert.match(steps({ ...target, schema: '' }, columns, changed(changes), 'sqlite')[0].sql, /^UPDATE Orders SET note = 'a\\b', total = NULL WHERE id = 7 AND CAST\(note AS TEXT\) = 'it''s' AND total = 1\.50$/)
})

test('keys, NULL and types that cannot be compared', () => {
  const row: Row = ['7', null, '0.1', 'x', '1']
  const update = (type: string, column: number, value: string, kind: 'postgres' | 'mysql') =>
    steps(target, columns.map((c, i) => i === column ? { ...c, type } : c), changed(new Map([[row, new Map([[column, value]])]])), kind)[0]
  assert.match(update('text', 1, 'x', 'postgres').sql, /AND note IS NULL$/)
  assert.match(update('float4', 2, '5', 'postgres').sql, /SET total = 5 WHERE id = 7 AND total = '0\.1'$/)
  assert.match(update('json', 2, '{}', 'postgres').sql, /AND total::text = '0\.1'$/)
  assert.match(update('float', 2, '5', 'mysql').sql, /WHERE id = 7$/)
  const key = update('int4', 0, '8', 'postgres')
  assert.ok(key.sql.endsWith('SET id = 8 WHERE id = 7') && key.read!.endsWith('WHERE id = 8'))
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

test('new rows', () => {
  const edits = emptyEdits(), empty: Row = [null, null, null, null, null], full: Row = [null, null, null, null, null]
  edits.added.push(empty, full)
  note(edits, full, 2, '5')
  note(edits, full, 1, null)
  assert.deepEqual(count(edits), { values: 0, rows: 0, added: 2, removed: 0, all: 2 })
  const sql = (kind: 'postgres' | 'mysql') => steps(target, columns, edits, kind).map(s => s.sql)
  assert.deepEqual(sql('postgres'), ['INSERT INTO sales."Orders" DEFAULT VALUES RETURNING id, note, total, sum', 'INSERT INTO sales."Orders" (note, total) VALUES (NULL, 5) RETURNING id, note, total, sum'])
  assert.deepEqual(sql('mysql'), ['INSERT INTO sales.Orders () VALUES ()', 'INSERT INTO sales.Orders (note, total) VALUES (NULL, 5)'])
  assert.match(steps(target, columns, edits, 'mysql')[0].read!, /WHERE id = LAST_INSERT_ID\(\)$/)
  note(edits, full, 0, '9')
  assert.match(steps(target, columns, edits, 'mysql')[1].read!, /WHERE id = 9$/)
  forget(edits, full, 1)
  assert.ok(!sql('mysql')[1].includes('note'))
  assert.equal(obstacle(target, columns, empty, 1, 'postgres', true), null)
  const row: Row = ['7', 'a', '1', 'x', '1']
  assert.deepEqual([...copyOf(target, columns, row, i => row[i], 'postgres')], [[1, 'a'], [2, '1']])
})

test('deleted rows', () => {
  const edits = emptyEdits(), a: Row = ['1', 'a', '1', 'x', '1'], b: Row = ['2', 'b', '1', 'x', '1'], fresh: Row = [null, null, null, null, null]
  edits.added.push(fresh)
  note(edits, a, 1, 'z')
  note(edits, b, 1, 'z')
  remove(edits, [a, fresh])
  assert.deepEqual(count(edits), { values: 1, rows: 1, added: 0, removed: 1, all: 2 })
  assert.deepEqual(steps(target, columns, edits, 'postgres').map(s => s.sql), ['DELETE FROM sales."Orders" WHERE id = 1', `UPDATE sales."Orders" SET note = 'z' WHERE id = 2 AND note = 'b'`])
  remove(edits, [a, b])
  assert.equal(edits.removed.size, 2)
  remove(edits, [a, b])
  assert.equal(count(edits).all, 0)
})

test('Oracle writes dates and long texts in its own way', () => {
  const plain = { schema: 'HR', table: 'T', columns: ['ID', 'NOTE', 'TOTAL'].map(name => table(name, { primary_key: name === 'ID' })) }
  const update = (type: string, old: string | null, next: string | null, numeric = false) => {
    const row: Row = ['7', 'a', old]
    const [step] = steps(plain, [columns[0], columns[1], { ...columns[2], type, numeric }], changed(new Map([[row, new Map([[2, next]])]])), 'oracle')
    return step.sql.replace('UPDATE HR.T SET TOTAL = ', '').replace(' WHERE ID = 7', '')
  }
  assert.equal(update('NUMBER', '1.5', '2', true), '2 AND TOTAL = 1.5')
  assert.equal(update('DATE', '2026-12-30 10:11:12', '2027-01-02'), "TO_DATE('2027-01-02', 'YYYY-MM-DD HH24:MI:SS') AND TOTAL = TO_DATE('2026-12-30 10:11:12', 'YYYY-MM-DD HH24:MI:SS')")
  assert.equal(update('TIMESTAMP(3)', null, '2027-01-02 03:04:05.6'), "TO_TIMESTAMP('2027-01-02 03:04:05.6', 'YYYY-MM-DD HH24:MI:SS.FF') AND TOTAL IS NULL")
  assert.match(update('TIMESTAMP WITH LOCAL TIME ZONE', null, 'x'), /^TO_TIMESTAMP_TZ\('x', '.*FF TZH:TZM'\)/)
  assert.equal(update('VARCHAR2(9)', 'a\\b', "it's"), "'it''s' AND TOTAL = 'a\\b'")
  assert.equal(update('NVARCHAR2(9)', 'a', 'ω'), "N'ω' AND TOTAL = 'a'")
  assert.equal(update('CLOB', 'a', "x'".repeat(501)), `TO_CLOB('${"x''".repeat(500)}') || TO_CLOB('x''') AND DBMS_LOB.COMPARE(TOTAL, TO_CLOB('a')) = 0`)
  assert.equal(update('LONG', 'a', 'b'), "'b'")
  const why = (type: string, value: string) => obstacle(plain, columns.map(c => ({ ...c, type })), ['7', value, '1'], 1, 'oracle')
  assert.equal(why('BINARY_DOUBLE', '1'), null)
  assert.equal(why('VARCHAR2(9)', '0xFF'), null)
  assert.match(why('RAW(2)', '0xFF')!, /Binary/)
  assert.match(why('HR.POINT', '?')!, /type HR.POINT/)
  const edits = emptyEdits()
  edits.added.push([null, null, null])
  const [insert] = steps(plain, columns, edits, 'oracle')
  assert.deepEqual([insert.sql, insert.read], ['INSERT INTO HR.T (ID) VALUES (DEFAULT)', 'SELECT ID, NOTE, TOTAL FROM HR.T WHERE ROWID = :row_id'])
})
