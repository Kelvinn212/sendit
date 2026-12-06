import { useCallback, useEffect, useRef, useState } from 'react'
import { api, errorMessage } from '../stores/api'
import type { Snapshot } from '../types'

export function useSnapshot() {
  const [snapshot, setSnapshot] = useState<Snapshot>()
  const [error, setError] = useState('')
  const running = useRef(false)
  const pending = useRef(false)
  const alive = useRef(false)

  const refresh = useCallback(async () => {
    if (!alive.current) return
    if (running.current) { pending.current = true; return }
    running.current = true
    do {
      pending.current = false
      try {
        const next = await api.snapshot()
        if (alive.current) {
          setSnapshot(next)
          setError('')
        }
      } catch (error) {
        if (alive.current) setError(errorMessage(error))
      }
    } while (alive.current && pending.current)
    running.current = false
  }, [])

  useEffect(() => {
    alive.current = true
    const controller = new AbortController()
    let timer: number | undefined
    const notify = () => {
      if (timer !== undefined) return
      timer = window.setTimeout(() => {
        timer = undefined
        void refresh()
      }, 180)
    }
    const connect = async () => {
      while (!controller.signal.aborted) {
        try { await api.subscribe(controller.signal, notify) } catch { /* Poll until the connection returns. */ }
        if (!controller.signal.aborted) await new Promise(resolve => setTimeout(resolve, 2500))
      }
    }
    void refresh()
    void connect()
    const heartbeat = window.setInterval(() => void refresh(), 6500)
    return () => {
      alive.current = false
      controller.abort()
      window.clearInterval(heartbeat)
      window.clearTimeout(timer)
    }
  }, [refresh])

  return { snapshot, error, refresh }
}
