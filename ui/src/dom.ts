export const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T

type Props = Record<string, unknown>

/** Creates an element. Names that start with "on" become listeners; texts are never read as HTML. */
export function el<K extends keyof HTMLElementTagNameMap>(tag: K, props: Props = {}, ...children: (Node | string)[]): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag)
  for (const [name, value] of Object.entries(props)) {
    if (name.startsWith('on')) node.addEventListener(name.slice(2), value as EventListener)
    else if (name in node && name !== 'list') (node as unknown as Props)[name] = value
    else node.setAttribute(name, String(value))
  }
  node.append(...children)
  return node
}

/** A window inside the window. Resolves with what `close` was given, or undefined after Escape. */
export function dialog<T>(title: string, build: (close: (value?: T) => void) => (Node | string)[]): Promise<T | undefined> {
  return new Promise(resolve => {
    let result: T | undefined
    const close = (value?: T) => { result = value; box.close() }
    const box = el('dialog', { 'aria-label': title }, el('h1', {}, title))
    box.append(...build(close))
    box.addEventListener('close', () => { box.remove(); resolve(result) })
    document.body.append(box)
    box.showModal()
  })
}

export async function confirm(title: string, text: string, action: string): Promise<boolean> {
  const yes = await dialog<boolean>(title, close => [
    el('p', {}, text),
    el('footer', {},
      el('button', { type: 'button', onclick: () => close(false) }, 'Go back'),
      el('button', { type: 'button', className: 'danger', onclick: () => close(true) }, action)),
  ])
  return yes === true
}
