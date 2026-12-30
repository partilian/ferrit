import { type News, api } from './api'
import { $, dialog, el } from './dom'

const DAY = 24 * 60 * 60 * 1000

let news: News | null = null

/** Asks whether there is a newer version, and shows the button for it. */
export async function look(): Promise<News | null> {
  news = await api.checkUpdate()
  const button = $('side-update')
  button.hidden = !news
  button.lastChild!.textContent = news ? `Update to ${news.version}` : ''
  return news
}

/** At the start and once a day. Without a network there is nothing to say. */
export function lookNowAndThen(wanted: () => boolean) {
  const quietly = () => { if (wanted() && !news) void look().catch(() => {}) }
  setTimeout(quietly, 3000)
  setInterval(quietly, DAY)
}

/** `mayClose` asks about everything that closing Ferrit would discard. */
export async function offerUpdate(mayClose: () => Promise<boolean>) {
  const found = news
  if (!found) return
  const about = await api.about()
  let open = true
  await dialog(`Ferrit ${found.version}`, close => {
    const message = el('p', { className: 'message', role: 'status' })
    const say = (text: string, state = '') => { message.textContent = text; message.dataset.state = state }
    const later = el('button', { type: 'button', onclick: () => close() }, 'Later')
    const start = el('button', { type: 'button', className: 'main', autofocus: true, onclick: async () => {
      if (!about.installed) {
        try { await api.openReleasePage(); close() } catch (error) { say(String(error), 'bad') }
        return
      }
      start.disabled = true
      try {
        say('Downloading…')
        await api.downloadUpdate(percent => say(`Downloading, ${percent}%`))
        // Closed in the meantime: then not now
        if (!open) return
        say('Installing…')
        if (await mayClose()) await api.installUpdate()
        else say('Nothing was changed.')
      } catch (error) { say(String(error), 'bad') }
      start.disabled = false
    } }, about.installed ? 'Update and restart' : 'Open download page')
    return [
      el('p', {}, `You have ${about.version}.`),
      ...(found.notes ? [el('pre', { className: 'value notes', tabIndex: 0 }, found.notes)] : []),
      el('p', {}, about.installed
        ? 'Ferrit closes, updates itself and starts again. Connections, tabs and history stay.'
        : 'This copy comes from the zip file. Close Ferrit and unpack the new version over it. Connections, tabs and history stay.'),
      message,
      el('footer', {}, later, start),
    ]
  })
  open = false
}
