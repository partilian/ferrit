import type { ObjectKind } from './api'

const PATHS = {
  sidebar: 'M7 4h10a4 4 0 0 1 4 4v8a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4V8a4 4 0 0 1 4-4zM9.5 4v16',
  minimize: 'M6 12h12',
  maximize: 'M8 6.5h8A1.5 1.5 0 0 1 17.5 8v8a1.5 1.5 0 0 1-1.5 1.5H8A1.5 1.5 0 0 1 6.5 16V8A1.5 1.5 0 0 1 8 6.5z',
  restore: 'M7 9h7a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1zM9.5 6H17a1 1 0 0 1 1 1v7.5',
  close: 'm7 7 10 10M17 7 7 17',
  plus: 'M12 5v14M5 12h14',
  settings: 'M4 7h9M17 7h3M4 17h3M11 17h9M15 4.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 1 0 0-4.4zM9 14.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 1 0 0-4.4z',
  run: 'M8 5.5v13l10.5-6.5z',
  script: 'M4 6v12l8-6zM12.5 6v12l8-6z',
  stop: 'M9 7h6a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H9a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2z',
  plan: 'M5 6h8M9 12h10M9 18h7M5 6v12h4M5 12h4',
  format: 'M4 6h16M8 11h12M8 16h9',
  export: 'M12 15V4M8 7.5 12 4l4 3.5M6 12v7h12v-7',
  database: 'M5 6c0-1.5 3.1-2.8 7-2.8S19 4.5 19 6s-3.1 2.8-7 2.8S5 7.5 5 6zM5 6v12c0 1.5 3.1 2.8 7 2.8s7-1.3 7-2.8V6M5 12c0 1.5 3.1 2.8 7 2.8s7-1.3 7-2.8',
  update: 'M12 4v11M7.5 10.5 12 15l4.5-4.5M5 19h14',
  clock: 'M12 4a8 8 0 1 0 0 16 8 8 0 1 0 0-16zM12 7.5V12l3 2',
  sessions: 'M9 11a3 3 0 1 0 0-6 3 3 0 1 0 0 6zM3.5 19c0-3 2.4-5 5.5-5s5.5 2 5.5 5M16 5.5a3 3 0 0 1 0 5.3M17 14.3c2.1.5 3.5 2.2 3.5 4.7',
  compare: 'M5 5h5v14H5zM14 5h5v14h-5zM7 9h1M7 12h1M16 12h1M16 15h1',
  snippet: 'M7 5H5v14h2M17 5h2v14h-2M9.5 12h5',
  folder: 'M4 8a2 2 0 0 1 2-2h4l2 2.5h6a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2z',
  schema: 'm12 4 8 4-8 4-8-4zM4 12l8 4 8-4M4 16l8 4 8-4',
  table: 'M7 5h10a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3V8a3 3 0 0 1 3-3zM4 10h16M10 10v9',
  view: 'M3 12s3.5-6 9-6 9 6 9 6-3.5 6-9 6-9-6-9-6zM12 9.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 1 0 0-5z',
  index: 'M5 6h14M5 12h9M5 18h5M17 11v8M14.5 16.5 17 19l2.5-2.5',
  sequence: 'M9 5 7 19M17 5l-2 14M5 9.5h15M4 14.5h15',
  code: 'm9 7-5 5 5 5M15 7l5 5-5 5',
  package: 'm12 3.5 7.5 4v9l-7.5 4-7.5-4v-9zM4.5 7.5l7.5 4 7.5-4M12 11.5v9',
}
export type IconName = keyof typeof PATHS

export const KIND_ICONS: Record<ObjectKind, IconName> = {
  table: 'table', view: 'view', index: 'index', sequence: 'sequence', procedure: 'code', function: 'code', package: 'package',
}

/** Only decoration: the element around it has the name. */
export function icon(name: IconName): SVGSVGElement {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  svg.setAttribute('viewBox', '0 0 24 24')
  svg.setAttribute('aria-hidden', 'true')
  svg.classList.add('icon')
  const path = document.createElementNS('http://www.w3.org/2000/svg', 'path')
  path.setAttribute('d', PATHS[name])
  svg.append(path)
  return svg
}

/** Fills the buttons of the page that name an icon. */
export function drawIcons() {
  for (const node of document.querySelectorAll<HTMLElement>('[data-icon]')) node.prepend(icon(node.dataset.icon as IconName))
}
