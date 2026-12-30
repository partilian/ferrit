import type { Peer } from './api'

export interface Placed { peer: Peer; level: number; /** How many wait for it, directly or behind others. */ holds: number }

/** Puts those who wait below the one they wait for. */
export function arrange(peers: Peer[]): Placed[] {
  const byId = new Map(peers.map(peer => [peer.id, peer]))
  // Somebody may wait for several, and one place in the list is enough
  const parent = new Map(peers.map(peer => [peer, peer.blocked_by.map(id => byId.get(id)).find(other => other && other !== peer)]))
  const below = Map.groupBy(peers, peer => parent.get(peer))
  const placed: Placed[] = []
  const seen = new Set<Peer>()
  const add = (peer: Peer, level: number): number => {
    if (seen.has(peer)) return 0
    seen.add(peer)
    const place: Placed = { peer, level, holds: 0 }
    placed.push(place)
    for (const next of below.get(peer) ?? []) if (!seen.has(next)) place.holds += 1 + add(next, level + 1)
    return place.holds
  }
  // First those who hold up others, that is what one looks for
  const roots = below.get(undefined) ?? []
  for (const peer of [...roots.filter(p => below.has(p)), ...roots.filter(p => !below.has(p))]) add(peer, 0)
  // Sessions that wait for each other in a circle have no first one
  for (const peer of peers) add(peer, 0)
  return placed
}
