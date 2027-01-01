/** What can be done with the keyboard in the whole window, and the keys for it. */
export const ACTIONS = [
  ['run', 'Run the statement under the cursor', 'Ctrl+Enter'],
  ['run-all', 'Run all statements', 'F5'],
  ['explain', 'Plan', 'Ctrl+E'],
  ['cancel', 'Cancel', 'Ctrl+.'],
  ['format', 'Format', 'Ctrl+Shift+F'],
  ['search', 'Search tables and code', 'Ctrl+K'],
  ['filter', 'Filter rows', 'Ctrl+Shift+L'],
  ['sidebar', 'Hide or show the sidebar', 'Ctrl+B'],
  ['new-tab', 'New tab', 'Ctrl+T'],
  ['close-tab', 'Close tab', 'Ctrl+W'],
  ['reopen-tab', 'Open the last closed tab again', 'Ctrl+Shift+T'],
  ['next-tab', 'Next tab', 'Ctrl+Tab'],
  ['previous-tab', 'Previous tab', 'Ctrl+Shift+Tab'],
] as const

export type Action = typeof ACTIONS[number][0]
/** Only what differs from the defaults. An empty text means no keys. */
export type Keys = Partial<Record<string, string>>
export type Pressed = Pick<KeyboardEvent, 'key' | 'code' | 'ctrlKey' | 'shiftKey' | 'altKey' | 'metaKey'>

// Where these are on an American keyboard, for layouts whose letters are not Latin
const SIGNS: Record<string, string> = {
  Period: '.', Comma: ',', Slash: '/', Semicolon: ';', Quote: "'", BracketLeft: '[', BracketRight: ']', Backslash: '\\', Minus: '-', Equal: '=', Backquote: '`',
}

function nameOf({ key, code }: Pressed): string | undefined {
  if (/^F([1-9]|1\d|2[0-4])$/.test(key) || ['Enter', 'Tab', 'PageUp', 'PageDown'].includes(key)) return key
  if (key === ' ') return 'Space'
  // With Shift the key has another sign, but it is the same key
  if (/^Digit\d$/.test(code)) return code.slice(5)
  if (/^[a-z]$/i.test(key)) return key.toUpperCase()
  if (/^[!-~]$/.test(key)) return key
  return /^Key[A-Z]$/.test(code) ? code.slice(3) : SIGNS[code]
}

/** Such as "Ctrl+Shift+F", or nothing for a key that cannot be used. */
export function chordOf(e: Pressed): string | undefined {
  const name = nameOf(e)
  if (!name || e.metaKey) return undefined
  return [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', name].filter(Boolean).join('+')
}

// The editor, the table and Windows need these themselves
const TAKEN: Record<string, string> = {
  'Ctrl+A': 'selects everything', 'Ctrl+C': 'copies', 'Ctrl+X': 'cuts', 'Ctrl+V': 'pastes', 'Ctrl+Shift+V': 'pastes',
  'Ctrl+Z': 'undoes', 'Ctrl+Y': 'repeats', 'Ctrl+Shift+Z': 'repeats', 'Ctrl+F': 'searches in the editor', 'Ctrl+Space': 'completes',
  'Alt+F4': 'closes the window', 'Alt+Space': 'belongs to Windows', 'Alt+Tab': 'belongs to Windows', 'Alt+Shift+Tab': 'belongs to Windows',
  F2: 'changes a cell', 'Shift+F10': 'opens the menu',
}

/** Why these keys cannot be used, or nothing if they can. */
export function objection(chord: string): string | undefined {
  if (TAKEN[chord]) return `${chord} ${TAKEN[chord]}.`
  const parts = chord.split('+')
  if (/^F\d+$/.test(parts.at(-1)!)) return undefined
  if (!/^(Ctrl|Alt)\+/.test(chord)) return 'Use Ctrl or Alt with another key, or one of the keys F1 to F24.'
  // AltGr is the same as Ctrl+Alt, and many layouts write signs with it
  if (chord.startsWith('Ctrl+Alt+')) return 'Ctrl+Alt is AltGr on many keyboards and writes signs there.'
  return undefined
}

export const keysOf = (action: Action, keys: Keys): string => keys[action] ?? ACTIONS.find(([id]) => id === action)![2]

/** Who has these keys. */
export const actionOf = (chord: string | undefined, keys: Keys): Action | undefined =>
  chord ? ACTIONS.find(([id]) => keysOf(id, keys) === chord)?.[0] : undefined

/** With other keys for one action. Defaults are left out, so that they may still change. */
export function withKeys(keys: Keys, action: Action, chord: string): Keys {
  const { [action]: _, ...others } = keys
  return chord === ACTIONS.find(([id]) => id === action)![2] ? others : { ...others, [action]: chord }
}

/** WebView2 would load the window anew, and all open sessions would be lost. */
export const reloads = (chord: string | undefined) => /^((Ctrl\+)?(Shift\+)?F5|Ctrl\+(Shift\+)?R)$/.test(chord ?? '')
