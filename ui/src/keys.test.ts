import assert from 'node:assert/strict'
import { test } from 'node:test'
import { ACTIONS, actionOf, chordOf, keysOf, objection, reloads, withKeys } from './keys.ts'

const press = (key: string, code: string, modifiers = '') => chordOf({
  key, code, ctrlKey: modifiers.includes('c'), altKey: modifiers.includes('a'), shiftKey: modifiers.includes('s'), metaKey: modifiers.includes('m'),
})

test('names of keys', () => {
  assert.equal(press('e', 'KeyE', 'c'), 'Ctrl+E')
  assert.equal(press('F', 'KeyF', 'cs'), 'Ctrl+Shift+F')
  assert.equal(press('Enter', 'NumpadEnter', 'c'), 'Ctrl+Enter')
  assert.equal(press('F5', 'F5'), 'F5')
  assert.equal(press('!', 'Digit1', 'cs'), 'Ctrl+Shift+1')
  for (const key of ['Control', 'Shift', 'Escape', 'ArrowDown', 'Dead']) assert.equal(press(key, '', 'c'), undefined)
  assert.equal(press('e', 'KeyE', 'cm'), undefined)
})

test('other layouts', () => {
  // Russian: the letter is not Latin, so the place counts
  assert.equal(press('у', 'KeyE', 'c'), 'Ctrl+E')
  assert.equal(press('ю', 'Period', 'c'), 'Ctrl+.')
  assert.equal(press('.', 'Slash', 'c'), 'Ctrl+.')
  // French: W is where Americans have Z
  assert.equal(press('w', 'KeyZ', 'c'), 'Ctrl+W')
})

test('the defaults can be used and differ', () => {
  for (const [id, , chord] of ACTIONS) {
    assert.equal(objection(chord), undefined)
    assert.equal(actionOf(chord, {}), id)
  }
})

test('keys that are refused', () => {
  for (const chord of ['Ctrl+C', 'F2', 'E', 'Shift+E', 'Tab', 'Ctrl+Alt+E']) assert.ok(objection(chord), chord)
  for (const chord of ['F9', 'Shift+F5', 'Alt+X', 'Ctrl+PageDown']) assert.equal(objection(chord), undefined)
})

test('changed keys', () => {
  const keys = withKeys({}, 'run', 'F9')
  assert.deepEqual(keys, { run: 'F9' })
  assert.equal(actionOf('F9', keys), 'run')
  assert.equal(actionOf('Ctrl+Enter', keys), undefined)
  assert.deepEqual(withKeys(keys, 'run', 'Ctrl+Enter'), {})
  const none = withKeys({}, 'explain', '')
  assert.equal(keysOf('explain', none), '')
  assert.equal(actionOf('Ctrl+E', none), undefined)
  assert.equal(actionOf(undefined, none), undefined)
})

test('reloading', () => {
  for (const chord of ['F5', 'Ctrl+F5', 'Shift+F5', 'Ctrl+R', 'Ctrl+Shift+R']) assert.ok(reloads(chord), chord)
  for (const chord of ['Ctrl+E', 'F6', undefined]) assert.ok(!reloads(chord))
})
