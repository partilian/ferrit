import { type Snippet, api } from './api'
import { confirm, dialog, el } from './dom'

/** Resolves with whether it was saved. */
function editSnippet(old: Snippet): Promise<boolean | undefined> {
  return dialog<boolean>(old.id ? 'Edit snippet' : 'New snippet', close => {
    const name = el('input', { value: old.name, required: true, autofocus: true, autocomplete: 'off', spellcheck: false, maxLength: 40 })
    const text = el('textarea', { value: old.text, required: true, spellcheck: false })
    const message = el('p', { className: 'message', role: 'status', 'data-state': 'bad' })
    const submit = async (e: Event) => {
      e.preventDefault()
      try { await api.saveSnippet({ id: old.id, name: name.value.trim(), text: text.value }); close(true) } catch (error) { message.textContent = String(error) }
    }
    return [el('form', { onsubmit: submit },
      el('label', { className: 'field' }, el('span', {}, 'Name, which you type in the editor'), name),
      el('label', { className: 'field' }, el('span', {}, 'SQL'), text,
        el('small', {}, 'Write ${table} for a place to fill in; Tab goes to the next one. Places with the same name are filled in together.')),
      message, el('footer', {}, el('button', { type: 'button', onclick: () => close() }, 'Close'), el('button', { className: 'main' }, 'Save')))]
  })
}

/** Resolves with the text of a snippet that should go into the editor. */
export function editSnippets(selected: string, canInsert: boolean, changed: (list: Snippet[]) => void): Promise<string | undefined> {
  return dialog<string>('Snippets', close => {
    const list = el('div', { className: 'snippets' })
    const load = async () => {
      const snippets = await api.snippets()
      changed(snippets)
      list.replaceChildren(...snippets.map(snippet => el('div', { title: snippet.text }, el('b', {}, snippet.name), el('code', {}, snippet.text.replace(/\s+/g, ' ')),
        el('button', { type: 'button', disabled: !canInsert, 'aria-label': `Insert ${snippet.name}`, onclick: () => close(snippet.text) }, 'Insert'),
        el('button', { type: 'button', 'aria-label': `Edit ${snippet.name}`, onclick: async () => { if (await editSnippet(snippet)) await load() } }, 'Edit'),
        el('button', { type: 'button', 'aria-label': `Delete ${snippet.name}`, onclick: async () => {
          if (!await confirm('Delete snippet', `Delete ${snippet.name}?`, 'Delete')) return
          await api.deleteSnippet(snippet.id)
          await load()
        } }, 'Delete'))))
      if (!snippets.length) list.append(el('p', { className: 'empty' }, 'There are no snippets yet.'))
    }
    void load()
    return [el('p', {}, 'Type the name of a snippet in the editor and choose it from the suggestions.'), list,
      el('footer', {}, el('button', { type: 'button', onclick: async () => { if (await editSnippet({ id: 0, name: '', text: selected })) await load() } }, selected ? 'New from selection' : 'New snippet'),
        el('span', { className: 'gap' }), el('button', { type: 'button', onclick: () => close() }, 'Close'))]
  })
}
