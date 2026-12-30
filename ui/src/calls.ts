// Writes a statement that calls a procedure or function, for the user to fill in.

import type { Kind, Routine } from './api'
import { written } from './names.ts'

/** Types that can be declared only with a length. */
const NEEDS_LENGTH = /^(N?VARCHAR2?|N?CHAR|RAW)$/i
/** Types that DBMS_OUTPUT can print. */
const PRINTABLE = /^(N?VARCHAR2?|N?CHAR|N?CLOB|NUMBER|INTEGER|PLS_INTEGER|BINARY_INTEGER|BINARY_FLOAT|BINARY_DOUBLE|FLOAT|DATE|TIMESTAMP.*)$/i

const comment = (text: string) => text.replaceAll('*/', '* /').replaceAll('\n', ' ')

/** `path` is the schema, then the package if there is one. */
export function call(kind: Kind, path: string[], routine: Routine): string {
  const name = [...path, routine.name].filter(Boolean).map(part => written(part, kind)).join('.')
  return kind === 'mysql' ? mysql(name, routine) : oracle(name, routine)
}

function mysql(name: string, { kind, parameters }: Routine): string {
  const variable = (p: Routine['parameters'][0]) => `@${/^\w+$/.test(p.name) ? p.name : `\`${p.name.replaceAll('`', '``')}\``}`
  const lines = parameters.map((p, i) =>
    `  ${p.direction === 'in' || kind === 'function' ? 'NULL' : variable(p)}${i < parameters.length - 1 ? ',' : ''} /* ${comment(`${p.name} ${p.type}, ${p.direction || 'in'}`)} */`)
  const list = lines.length ? `(\n${lines.join('\n')}\n)` : '()'
  if (kind === 'function') return `SELECT ${name}${list};\n`
  const out = parameters.filter(p => p.direction !== 'in')
  const set = out.filter(p => p.direction === 'in out').map(p => `SET ${variable(p)} = NULL;\n`).join('')
  return `${set}CALL ${name}${list};\n${out.length ? `SELECT ${out.map(variable).join(', ')};\n` : ''}`
}

function oracle(name: string, { parameters, returns }: Routine): string {
  const needed = parameters.filter(p => !p.optional)
  const optional = parameters.filter(p => p.optional)
  const out = needed.filter(p => p.direction !== 'in')
  const type = (text: string) => NEEDS_LENGTH.test(text) ? `${text}(${/^N/i.test(text) ? 2000 : /^CHAR$/i.test(text) ? 2000 : 32767})` : text
  // A parameter may have this name itself
  let result = 'RESULT'
  while (parameters.some(p => p.name === result)) result += '_'
  const variables = out.map(p => [written(p.name, 'oracle'), p.type])
  if (returns) variables.push([result, returns])
  const declare = variables.length ? `DECLARE\n${variables.map(([name, text]) => `  ${name} ${type(text)};\n`).join('')}` : ''
  const lines = needed.map((p, i) => {
    const parameter = written(p.name, 'oracle')
    return `    ${parameter} => ${p.direction === 'in' ? 'NULL' : parameter}${i < needed.length - 1 ? ',' : ''} -- ${comment(`${p.type}, ${p.direction}`)}\n`
  })
  const more = optional.length ? `  -- May be added: ${comment(optional.map(p => `${p.name} (${p.type}, ${p.direction})`).join(', '))}\n` : ''
  const print = variables.filter(([, text]) => PRINTABLE.test(text)).map(([name]) => `  dbms_output.put_line('${name.replaceAll("'", "''")} = ' || ${name});\n`).join('')
  return `${declare}BEGIN\n${more}  ${returns ? `${result} := ` : ''}${name}${lines.length ? `(\n${lines.join('')}  )` : ''};\n${print}END;\n/\n`
}
