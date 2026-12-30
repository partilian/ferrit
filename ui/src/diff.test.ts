import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { Peer } from './api.ts'
import { arrange } from './arrange.ts'
import { type Entry, comparable, diffLines, script, sortByUse, stateOf, withSchema } from './diff.ts'

test('names of schemas', () => {
  const text = `CREATE TABLE "a"."t" (id int DEFAULT nextval('a.t_seq'::regclass), x a.kind, note text DEFAULT 'data.x', "a" int); -- ba.t, t.a.b`
  assert.equal(withSchema(text, 'a', null, 'postgres'), `CREATE TABLE "t" (id int DEFAULT nextval('t_seq'::regclass), x kind, note text DEFAULT 'data.x', "a" int); -- ba.t, t.a.b`)
  assert.match(withSchema(text, 'a', 'New one', 'postgres'), /CREATE TABLE "New one"\."t".*nextval\('"New one"\.t_seq'/)
  assert.equal(withSchema('CREATE TABLE `s`.`t` (`s` int)', 's', null, 'mysql'), 'CREATE TABLE `t` (`s` int)')
  assert.equal(comparable('CREATE TABLE `s`.`t` (\n  a int  \n) ENGINE=InnoDB AUTO_INCREMENT=17 CHARSET=x;\n', 's', 'mysql'), 'CREATE TABLE `t` (\n  a int\n) ENGINE=InnoDB CHARSET=x;')
  assert.equal(comparable('CREATE DEFINER=`u`@`%` PROCEDURE `s`.`p`() x', 's', 'mysql'), 'CREATE PROCEDURE `p`() x')
})

test('differences by lines', () => {
  const show = (a: string, b: string) => diffLines(a, b).map(l => l.sign + l.text)
  assert.deepEqual(show('a\nb\nc\nd', 'a\nx\nc\nd\ne'), [' a', '-b', '+x', ' c', ' d', '+e'])
  assert.deepEqual(show('a', 'a'), [' a'])
  assert.deepEqual(show('a\na', 'a\na\na'), [' a', ' a', '+a'])
  const long = Array.from({ length: 3000 }, (_, i) => `x${i}`)
  assert.equal(diffLines(long.join('\n'), long.map(l => `${l}y`).join('\n')).length, 6000)
})

test('a script', () => {
  const entries: Entry[] = [
    { kind: 'table', name: 'child', left: '1' }, { kind: 'table', name: 'parent', left: '1' }, { kind: 'sequence', name: 'child_seq', left: '1' },
    { kind: 'view', name: 'v', left: '1', right: '2' }, { kind: 'table', name: 'changed', left: '1', right: '2' }, { kind: 'table', name: 'old', right: '1' }, { kind: 'table', name: 'same', left: '1', right: '1' },
  ]
  assert.deepEqual(entries.map(stateOf), ['left', 'left', 'left', 'different', 'different', 'right', 'same'])
  const texts = ['CREATE TABLE a.child (p int REFERENCES a.parent, id int DEFAULT nextval(\'a.child_seq\'));', 'CREATE TABLE a.parent (id int);',
    '-- Put together from the catalog, without owner and privileges.\nCREATE SEQUENCE a.child_seq;\nALTER SEQUENCE a.child_seq OWNED BY a.child.id;', 'CREATE OR REPLACE VIEW a.v AS SELECT 1;', 'CREATE TABLE a.changed (x int);', '', '']
  const text = script(entries, new Map(entries.map((e, i) => [e, texts[i]])), 'a', 'b', 'postgres')
  const order = ['Differs, to be changed by hand: table changed', 'Only on the right side, not dropped: table old', 'CREATE SEQUENCE "b".child_seq', 'CREATE TABLE "b".parent', 'CREATE TABLE "b".child ', 'VIEW "b".v', 'OWNED BY "b".child.id'].map(part => text.indexOf(part))
  assert.ok(order.every((at, i) => at >= 0 && (!i || order[i - 1] < at)), `${order}\n${text}`)
  assert.ok(!text.includes('TABLE "b".changed') && !text.includes('same') && !text.includes('Put together'))
  // Two that name each other are both there
  assert.equal(sortByUse([{ kind: 'table', name: 'a', text: 'b' }, { kind: 'table', name: 'b', text: 'a' }]).length, 2)
})

test('who waits for whom', () => {
  const peer = (id: string, ...blocked_by: string[]) => ({ id, blocked_by }) as Peer
  const show = (...peers: Peer[]) => arrange(peers).map(p => `${p.level}${p.peer.id}${p.holds}`)
  assert.deepEqual(show(peer('1'), peer('2', '3'), peer('3'), peer('4', '2'), peer('5', '3', '1')), ['033', '121', '240', '150', '010'])
  assert.deepEqual(show(peer('1', '2'), peer('2', '1'), peer('3', '99')).sort(), ['011', '030', '120'])
})
