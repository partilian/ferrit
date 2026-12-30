import assert from 'node:assert/strict'
import { test } from 'node:test'
import { inText, namesAt, written } from './names.ts'

/** The bar marks the cursor. */
const at = (text: string) => {
  const cursor = text.indexOf('|')
  const names = namesAt(text.replace('|', ''), cursor, 'postgres')
  return names.tables.map(t => t.path.join('.') + (t.alias ? ` ${t.alias}` : ''))
}

test('tables and aliases', () => {
  assert.deepEqual(at('select | from orders o join sales.customer as c on c.id = o.id, extra where a = 1'), ['orders o', 'sales.customer c', 'extra'])
  assert.deepEqual(at('select o.| from "Odd name" o'), ['Odd name o'])
  assert.deepEqual(at('update t set | where x = 1'), ['t'])
  assert.deepEqual(at('insert into t (|) values (1, 2)'), ['t'])
  assert.deepEqual(at('delete from t where |'), ['t'])
})

test('only the statement with the cursor', () => {
  assert.deepEqual(at('select * from a; select | from b; select * from c'), ['b'])
  assert.deepEqual(at("select ';' from a where |"), ['a'])
})

test('unfinished statements', () => {
  assert.deepEqual(at('select * from |'), [])
  assert.deepEqual(at('select * from sales.|'), ['sales'])
  assert.deepEqual(at('select * from a where x in (select y from b where |'), ['a', 'b'])
  assert.deepEqual(at('select a, b, c from t order by a, |'), ['t'])
})

test('names defined with WITH', () => {
  assert.deepEqual(namesAt('with x as (select 1), y as (select 2) select * from ', 52, 'postgres').local, ['x', 'y'])
})

test('texts and comments', () => {
  const inside = (text: string) => inText(text.replace('|', ''), text.indexOf('|'), 'postgres')
  for (const text of ["select 'a|b'", "select '|", '-- a|', '/* a| */', 'select $$ a| $$']) assert.ok(inside(text), text)
  for (const text of ["select 'a'|", 'select a|', '-- a\nselect |', '/* a */|']) assert.ok(!inside(text), text)
})

test('MySQL', () => {
  const sql = "select 'it\\'s from x' # from y\n, 1 from `Odd name` o join shop.b"
  assert.deepEqual(namesAt(sql, 0, 'mysql').tables, [{ path: ['Odd name'], alias: 'o' }, { path: ['shop', 'b'], alias: null }])
  assert.ok(inText('select 1 # note', 13, 'mysql') && inText('select "abc', 10, 'mysql') && !inText('select `abc', 10, 'mysql'))
  assert.equal(written('a`b', 'mysql'), '`a``b`')
  assert.equal(written('key', 'mysql'), '`key`')
  assert.equal(written('key', 'postgres'), 'key')
})
