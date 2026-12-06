import { invoke } from '@tauri-apps/api/core'
import type { Item, Progress, Settings, Snapshot } from '../types'

export class ApiError extends Error {
  constructor(readonly code: number, message: string) {
    super(message)
  }
}

type SettingsPatch = Partial<Omit<Settings, 'trusted'>> & { remove_trusted?: string[] }

interface Control {
  port: number
  key: string
}

let control: Promise<Control> | undefined

async function endpoint(path: string, options: RequestInit = {}) {
  const { port, key } = await (control ??= invoke<Control>('bootstrap').catch(error => {
    control = undefined
    throw error
  }))
  const headers = new Headers(options.headers)
  headers.set('X-Sendit-Admin', key)
  return fetch(`http://127.0.0.1:${port}/api/${path}`, { ...options, headers, cache: 'no-store' })
}

async function request<T>(path: string, options?: RequestInit): Promise<T> {
  const timeout = new AbortController()
  const timer = window.setTimeout(() => timeout.abort(), 55_000)
  let response: Response
  try {
    response = await endpoint(path, { signal: timeout.signal, ...options })
  } catch (error) {
    if (options?.signal?.aborted) throw error
    throw new ApiError(0, 'Connection interrupted')
  } finally {
    window.clearTimeout(timer)
  }
  if (!response.ok) {
    const error = await response.json().catch(() => ({}))
    throw new ApiError(response.status, error.message || `Sendit could not finish the request (${response.status})`)
  }
  return (response.status === 204 ? undefined : await response.json()) as T
}

function post<T>(path: string, payload: object) {
  return request<T>(path, {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(payload),
  })
}

export const api = {
  snapshot: () => request<Snapshot>('snapshot'),
  settings: (settings: SettingsPatch) => post<void>('settings', settings),
  offer: (id: string, target: string, item: Item, pin?: string) => post<Progress>('offers', { id, target, item, pin }),
  status: (id: string) => request<Progress>(`transfers/${id}`),
  chunk: (id: string, offset: number, checksum: string, data: ArrayBuffer) => request<Progress>(`transfers/${id}`, {
    method: 'PUT',
    body: data,
    headers: {
      'Content-Type': 'application/octet-stream',
      'X-Sendit-Offset': String(offset),
      'X-Sendit-Length': String(data.byteLength),
      'X-Sendit-Checksum': checksum,
    },
  }),
  decision: (id: string, accept: boolean, trust = false) => post<Progress>(`transfers/${id}/decision`, { accept, trust }),
  open: (id: string, reveal: boolean) => invoke('open_received', { id, reveal }),
  subscribe: async (signal: AbortSignal, update: () => void) => {
    const response = await endpoint('events', { signal })
    if (!response.ok || !response.body) throw new Error('Update stream unavailable')
    const reader = response.body.getReader()
    const decoder = new TextDecoder()
    let pending = ''
    try {
      while (!signal.aborted) {
        const { done, value } = await reader.read()
        if (done) break
        pending += decoder.decode(value, { stream: true })
        const last = pending.lastIndexOf('\n\n')
        if (last < 0) continue
        if (pending.slice(0, last).includes('data:')) update()
        pending = pending.slice(last + 2)
      }
    } finally {
      await reader.cancel().catch(() => {})
    }
  },
}

export async function copyText(text: string) {
  if (navigator.clipboard) {
    try {
      await navigator.clipboard.writeText(text)
      return
    } catch { /* Some native WebViews only support the selection fallback. */ }
  }
  const element = document.createElement('textarea')
  element.value = text
  element.style.cssText = 'position:fixed;left:0;top:0;opacity:0;font-size:16px;pointer-events:none'
  const active = document.activeElement as HTMLElement | null
  const dialog = active?.closest('dialog')
  const container = dialog ?? document.body
  container.append(element)
  element.focus()
  element.select()
  element.setSelectionRange(0, text.length)
  const copied = document.execCommand('copy')
  element.remove()
  active?.focus()
  if (!copied) throw new Error('Clipboard unavailable. Select and copy the text manually.')
}

export function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}
