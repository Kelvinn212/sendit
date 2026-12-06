import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { ArrowDownToLine, CircleAlert, Moon, RotateCw, Sun, X } from 'lucide-react'
import { MotionConfig } from 'framer-motion'
import { IncomingDialog, PinDialog } from './components/Dialogs'
import { HistoryView } from './components/HistoryView'
import { SettingsView } from './components/SettingsView'
import { NearbyCard, TransferCard, type ShareTab } from './components/ShareView'
import { useQueue } from './hooks/useQueue'
import { useSnapshot } from './hooks/useSnapshot'
import { api, errorMessage } from './stores/api'
import type { Device, QueueRow, Settings } from './types'

const pages = [
  { id: 'share', label: 'Share' },
  { id: 'history', label: 'History' },
  { id: 'settings', label: 'Settings' },
] as const

type Page = (typeof pages)[number]['id']
type Prompt = { device: Device; submit: (pin?: string) => void }

export default function App() {
  const [page, setPage] = useState<Page>('share')
  const [tab, setTab] = useState<ShareTab>('files')
  const [message, setMessage] = useState('')
  const [targetId, setTargetId] = useState('')
  const [showIncoming, setShowIncoming] = useState(false)
  const [prompt, setPrompt] = useState<Prompt>()
  const [notice, setNotice] = useState('')
  const [themeOverride, setThemeOverride] = useState<Settings['theme']>()
  const [savingTheme, setSavingTheme] = useState(false)
  const [systemDark, setSystemDark] = useState(() => matchMedia('(prefers-color-scheme: dark)').matches)
  const requestIds = useRef(new Set<string>())
  const noticeTimeout = useRef<number | undefined>(undefined)
  const { snapshot, error, refresh } = useSnapshot()
  const queue = useQueue(refresh)
  const theme = themeOverride ?? snapshot?.settings.theme ?? 'system'
  const dark = theme === 'dark' || (theme === 'system' && systemDark)
  const pending = useMemo(() =>
    snapshot?.records.filter(record => record.direction === 'received' && record.phase === 'pending') ?? [], [snapshot])

  const notify = useCallback((text: string) => {
    setNotice(text)
    window.clearTimeout(noticeTimeout.current)
    noticeTimeout.current = window.setTimeout(() => setNotice(''), 4500)
  }, [])

  useEffect(() => {
    const media = matchMedia('(prefers-color-scheme: dark)')
    const sync = (event: MediaQueryListEvent) => setSystemDark(event.matches)
    const preventFileNavigation = (event: DragEvent) => {
      if (event.dataTransfer?.types.includes('Files')) event.preventDefault()
    }
    media.addEventListener('change', sync)
    window.addEventListener('dragover', preventFileNavigation)
    window.addEventListener('drop', preventFileNavigation)
    return () => {
      media.removeEventListener('change', sync)
      window.removeEventListener('dragover', preventFileNavigation)
      window.removeEventListener('drop', preventFileNavigation)
      window.clearTimeout(noticeTimeout.current)
    }
  }, [])

  useEffect(() => {
    document.documentElement.dataset.theme = dark ? 'dark' : 'light'
    document.querySelector('meta[name="theme-color"]')?.setAttribute('content', dark ? '#0C0C0D' : '#F4F4F5')
  }, [dark])

  useEffect(() => {
    if (themeOverride !== undefined && themeOverride === snapshot?.settings.theme) setThemeOverride(undefined)
  }, [snapshot?.settings.theme, themeOverride])

  useEffect(() => {
    if (prompt) return
    if (pending.some(record => !requestIds.current.has(record.id))) setShowIncoming(true)
    requestIds.current = new Set(pending.map(record => record.id))
    if (!pending.length) setShowIncoming(false)
  }, [pending, prompt])

  async function changeTheme(next: Settings['theme']) {
    if (!snapshot || savingTheme) return
    setThemeOverride(next)
    setSavingTheme(true)
    try {
      await api.settings({ theme: next })
      await refresh()
    } catch (error) {
      setThemeOverride(undefined)
      notify(errorMessage(error))
    } finally {
      setSavingTheme(false)
    }
  }

  const devices = snapshot?.devices ?? []
  const target = devices.find(device => device.id === targetId)
  const canReveal = snapshot?.me.platform !== 'ios' && snapshot?.me.platform !== 'android'
  const toggleLabel = dark ? 'Switch to light mode' : 'Switch to dark mode'
  const connectionLabel = error ? 'Disconnected' : snapshot ? 'Connected' : 'Connecting'
  const requestPin = (device: Device, submit: Prompt['submit']) => {
    if (device.pin) setPrompt({ device, submit })
    else submit()
  }

  function sendTo(device: Device) {
    if (tab === 'files' && queue.rows.some(row => row.state === 'ready')) {
      requestPin(device, pin => queue.sendFiles(device, pin))
    } else if (tab === 'text' && message.trim() && new TextEncoder().encode(message).length <= 32 * 1024) {
      requestPin(device, pin => {
        queue.sendText(message, device, pin)
        setMessage('')
      })
    }
  }

  function retry(row: QueueRow) {
    if (!row.device) return
    const device = devices.find(peer => peer.id === row.device?.id) ?? row.device
    if (row.errorCode === 403 || (device.pin && !row.pin)) {
      setPrompt({ device, submit: pin => queue.retry(row, pin) })
    } else {
      queue.retry(row)
    }
  }

  return (
    <MotionConfig reducedMotion="user">
      <div className="app-shell">
        <header className="topbar">
          <button className="brand" type="button" aria-label="Sendit home" onClick={() => setPage('share')}>
            <img src="/sendit.svg" alt="" width="22" height="22" />
            <span>Sendit</span>
          </button>
          <nav className="main-nav" aria-label="Main navigation">
            {pages.map(({ id, label }) => (
              <button type="button" key={id} aria-current={page === id ? 'page' : undefined}
                className={page === id ? 'nav-item current' : 'nav-item'} onClick={() => setPage(id)}>
                {label}
              </button>
            ))}
          </nav>
          <div className="header-actions">
            {pending.length > 0 && (
              <button className="icon-button incoming-button" type="button" title="Incoming transfers"
                aria-label={pending.length + ' pending incoming transfers'} onClick={() => setShowIncoming(true)}>
                <ArrowDownToLine size={17} strokeWidth={1.7} />
                <span className="incoming-count" aria-hidden="true">{pending.length > 99 ? '99+' : pending.length}</span>
              </button>
            )}
            <button className="icon-button theme-toggle" type="button" title={toggleLabel} aria-label={toggleLabel}
              disabled={!snapshot || savingTheme} onClick={() => void changeTheme(dark ? 'light' : 'dark')}>
              {dark ? <Sun size={17} strokeWidth={1.7} /> : <Moon size={17} strokeWidth={1.7} />}
            </button>
            <span className={'status-dot ' + (error ? 'offline' : snapshot ? 'online' : 'connecting')}
              role="img" aria-label={connectionLabel} title={connectionLabel} />
          </div>
        </header>

        <main className="workspace" id="main" aria-label={pages.find(item => item.id === page)?.label}>
          {page === 'share' && (
            <div className="share-layout">
              <NearbyCard devices={devices} target={target} onSelect={device => setTargetId(device.id)} />
              <TransferCard tab={tab} onTab={setTab} rows={queue.rows} target={target} text={message} onText={setMessage}
                onFiles={queue.enqueue} onSend={() => { if (target) sendTo(target) }} onRetry={retry} onRemove={queue.remove}
                onClear={queue.clearCompleted} onNotice={notify} android={snapshot?.me.platform === 'android'} />
            </div>
          )}
          {page === 'history' && <HistoryView records={snapshot?.records ?? []} canReveal={canReveal} onNotice={notify} />}
          {page === 'settings' && (snapshot
            ? <SettingsView snapshot={snapshot} theme={theme} onThemeChange={setThemeOverride} onRefresh={refresh} />
            : <div className="panel loading-panel" role="status">Loading…</div>)}
        </main>
        {showIncoming && pending.length > 0 && !prompt && (
          <IncomingDialog records={pending} onClose={() => setShowIncoming(false)} onRefresh={refresh} />
        )}
        {prompt && <PinDialog device={prompt.device} onClose={() => setPrompt(undefined)}
          onSubmit={pin => { prompt.submit(pin); setPrompt(undefined) }} />}
        {error && <div className="notice error-notice" role="alert"><CircleAlert size={16} /><span>{error}</span>
          <button className="icon-button compact" type="button" aria-label="Retry connection" title="Retry connection" onClick={() => void refresh()}><RotateCw size={16} /></button></div>}
        {notice && !error && <div className="notice" role="status"><span>{notice}</span>
          <button className="icon-button compact" type="button" aria-label="Dismiss notification" onClick={() => setNotice('')}><X size={16} /></button></div>}
      </div>
    </MotionConfig>
  )
}
