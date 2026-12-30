import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { Routine } from './api.ts'
import { call } from './calls.ts'

const parameter = (name: string, type: string, direction = 'in', optional = false) => ({ name, type, direction, optional })

test('a function of an Oracle package', () => {
  const routine: Routine = { name: 'PAY', kind: 'function', returns: 'NUMBER', parameters: [
    parameter('P_ID', 'NUMBER'), parameter('Odd name', 'VARCHAR2', 'out'), parameter('P_NOTE', 'VARCHAR2', 'in', true)] }
  assert.equal(call('oracle', ['HR', 'SALARY'], routine), `DECLARE
  "Odd name" VARCHAR2(32767);
  RESULT NUMBER;
BEGIN
  -- May be added: P_NOTE (VARCHAR2, in)
  RESULT := HR.SALARY.PAY(
    P_ID => NULL, -- NUMBER, in
    "Odd name" => "Odd name" -- VARCHAR2, out
  );
  dbms_output.put_line('"Odd name" = ' || "Odd name");
  dbms_output.put_line('RESULT = ' || RESULT);
END;
/
`)
})

test('an Oracle procedure without parameters', () => {
  assert.equal(call('oracle', ['HR'], { name: 'CLEAN', kind: 'procedure', returns: null, parameters: [] }), 'BEGIN\n  HR.CLEAN;\nEND;\n/\n')
})

test('MySQL', () => {
  const routine: Routine = { name: 'p', kind: 'procedure', returns: null, parameters: [parameter('a', 'int'), parameter('b', 'varchar(5)', 'in out')] }
  assert.equal(call('mysql', ['shop'], routine), 'SET @b = NULL;\nCALL shop.p(\n  NULL, /* a int, in */\n  @b /* b varchar(5), in out */\n);\nSELECT @b;\n')
  assert.equal(call('mysql', ['shop'], { name: 'f x', kind: 'function', returns: 'int', parameters: [parameter('a', 'int')] }), 'SELECT shop.`f x`(\n  NULL /* a int, in */\n);\n')
})
