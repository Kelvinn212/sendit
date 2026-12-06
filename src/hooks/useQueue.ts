import { useRef, useState } from 'react'
import { api, ApiError, errorMessage } from '../stores/api'
import { hashChunk, hashFile, newId, readChunk, releaseArchive, type SelectedFile } from '../stores/files'
import { readPackageVersion } from '../stores/packageVersion'
import type { Device, QueueRow } from '../types'

function lanes(count: number) {
  let active = 0
  const waiting: (() => void)[] = []
  return async <T,>(task: () => Promise<T>) => {
    if (active < count) active++
    else await new Promise<void>(resolve => waiting.push(resolve))
    try {
      return await task()
    } finally {
      const next = waiting.shift()
      if (next) next()
      else active--
    }
  }
}

const wait = (ms: number) => new Promise(resolve => setTimeout(resolve, ms))

export function useQueue(refresh: () => Promise<void>) {
  const [rows, setRows] = useState<QueueRow[]>([])
  const busy = useRef(new Set<string>())
  const prepare = useRef(lanes(2))
  const send = useRef(lanes(2))

  const patch = (key: string, changes: Partial<QueueRow>) =>
    setRows(current => current.map(row => row.key === key ? { ...row, ...changes } : row))

  const enqueue = (files: SelectedFile[]) => {
    setRows(current => [...current, ...files.map(({ file, relative }): QueueRow => {
      const key = newId()
      return {
        key, id: key, file, item: { name: file.name, size: file.size, relative },
        state: 'ready', offset: 0, speed: 0,
      }
    })])
  }

  const run = async (row: QueueRow, device: Device, pin?: string) => {
    if (busy.current.has(row.key)) return
    busy.current.add(row.key)
    const fresh = [410, 403, 429, 426].includes(row.errorCode ?? 0) || row.device?.id !== device.id
    const id = fresh && row.device ? newId() : row.id
    const item = { ...row.item }
    patch(row.key, { id, device, pin, error: undefined, errorCode: undefined, state: 'preparing' })
    try {
      const file = row.file
      if (file && !item.sha256) {
        await prepare.current(async () => {
          item.sha256 = await hashFile(file, percent => patch(row.key, { hashPercent: percent }))
          if (file instanceof File) item.version = await readPackageVersion(file)
        })
        patch(row.key, { item })
      }
      let progress = await api.offer(id, device.id, item, pin)
      if (progress.phase === 'pending') {
        patch(row.key, { state: 'waiting', offset: progress.offset })
        const expires = Date.now() + 5 * 60_000
        while (progress.phase === 'pending') {
          if (Date.now() >= expires) throw new Error('Still waiting for approval. Retry to check again.')
          await wait(900)
          progress = await api.status(id)
        }
      }
      if (progress.phase === 'declined') throw new ApiError(410, 'Rejected by peer')
      if (file && progress.phase !== 'complete') {
        await send.current(async () => {
          patch(row.key, { state: 'sending', offset: progress.offset, speed: progress.speed })
          while (progress.phase === 'accepted') {
            const offset = progress.offset
            const bytes = await readChunk(file, offset)
            progress = await api.chunk(id, offset, hashChunk(bytes), bytes)
            patch(row.key, { offset: progress.offset, speed: progress.speed })
            if (progress.phase === 'accepted' && progress.offset <= offset) throw new Error('Transfer position did not advance. Retry to resume.')
          }
        })
      }
      if (progress.phase !== 'complete') throw new Error('The receiving device did not finish the transfer')
      releaseArchive(file)
      patch(row.key, { state: 'complete', offset: item.size, file: undefined, pin: undefined })
    } catch (error) {
      patch(row.key, { state: 'failed', error: errorMessage(error), errorCode: error instanceof ApiError ? error.code : undefined })
    } finally {
      busy.current.delete(row.key)
      void refresh()
    }
  }

  const sendText = (text: string, device: Device, pin?: string) => {
    const key = newId()
    const row: QueueRow = {
      key, id: key, item: { name: 'Text message', size: new TextEncoder().encode(text).length, text },
      state: 'ready', offset: 0, speed: 0,
    }
    setRows(current => [...current, row])
    void run(row, device, pin)
  }

  return {
    rows, enqueue, sendText,
    sendFiles: (device: Device, pin?: string) => rows.filter(row => row.state === 'ready').forEach(row => void run(row, device, pin)),
    retry: (row: QueueRow, pin = row.pin) => { if (row.device) void run(row, row.device, pin) },
    remove: (key: string) => {
      if (busy.current.has(key)) return
      releaseArchive(rows.find(row => row.key === key)?.file)
      setRows(current => current.filter(row => row.key !== key))
    },
    clearCompleted: () => setRows(current => current.filter(row => row.state !== 'complete')),
  }
}
