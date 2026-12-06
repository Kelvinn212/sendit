import { useId, useState, type FormEvent } from 'react'
import { open } from '@tauri-apps/plugin-dialog'
import { FolderOpen, Monitor, Moon, Sun } from 'lucide-react'
import { api, errorMessage } from '../stores/api'
import type { Settings, Snapshot } from '../types'
import { Modal } from './Dialogs'

interface SettingsProps {
  snapshot: Snapshot
  theme: Settings['theme']
  onThemeChange: (theme: Settings['theme']) => void
  onRefresh: () => void | Promise<void>
}

const appearances = [
  { value: 'system', label: 'System', icon: Monitor },
  { value: 'light', label: 'Light', icon: Sun },
  { value: 'dark', label: 'Dark', icon: Moon },
] as const

type EditableSettings = Pick<Settings, 'alias' | 'receive_dir' | 'theme' | 'trust_enabled'>

export function SettingsView({ snapshot, theme, onThemeChange, onRefresh }: SettingsProps) {
  const ids = useId()
  const saved = snapshot.settings
  const [draft, setDraft] = useState<Partial<EditableSettings>>({})
  const [removed, setRemoved] = useState<string[]>([])
  const [manageTrusted, setManageTrusted] = useState(false)
  const [busy, setBusy] = useState(false)
  const [feedback, setFeedback] = useState('')
  const [error, setError] = useState('')

  const settings = { ...saved, ...draft, trusted: saved.trusted.filter(id => !removed.includes(id)) }
  const desktop = !['ios', 'android'].includes(snapshot.me.platform)
  const dirty = Object.entries(draft).some(([key, value]) => saved[key as keyof EditableSettings] !== value)
    || settings.trusted.length !== saved.trusted.length

  const update = <K extends keyof EditableSettings,>(key: K, value: EditableSettings[K]) => {
    setDraft(previous => ({ ...previous, [key]: value }))
    setFeedback('')
    setError('')
  }

  const chooseFolder = async () => {
    try {
      const folder = await open({ directory: true, multiple: false, defaultPath: settings.receive_dir })
      if (typeof folder === 'string') update('receive_dir', folder)
    } catch (error) {
      setError(errorMessage(error))
    }
  }

  const toggleTrusted = (id: string) => {
    setRemoved(previous => previous.includes(id) ? previous.filter(item => item !== id) : [...previous, id])
    setFeedback('')
    setError('')
  }

  const save = async (event: FormEvent) => {
    event.preventDefault()
    if (busy || !dirty) return
    setError('')
    setFeedback('')
    if (!settings.alias.trim() || (desktop && !settings.receive_dir.trim())) {
      setError(!settings.alias.trim() ? 'Enter a device name.' : 'Choose a save folder.')
      return
    }
    setBusy(true)
    try {
      const changes: Partial<Settings> = { ...draft }
      if (changes.alias !== undefined) changes.alias = changes.alias.trim()
      if (removed.length > 0) changes.trusted = settings.trusted
      await api.settings(changes)
      if (settings.theme !== saved.theme) onThemeChange(settings.theme)
      await onRefresh()
      setDraft({})
      setRemoved([])
      setFeedback('Saved')
    } catch (error) {
      setError(errorMessage(error))
    } finally {
      setBusy(false)
    }
  }

  return (
    <>
      <form className="panel settings-view" aria-label="Settings" onSubmit={event => void save(event)}>
        <label className="field settings-row">
          <span className="settings-copy">Device name</span>
          <input required maxLength={48} value={settings.alias} onChange={event => update('alias', event.target.value)} />
        </label>
        {desktop && (
          <div className="field settings-row">
            <label className="settings-copy" htmlFor={ids + '-folder'}>Save folder</label>
            <div className="settings-input-row">
              <input id={ids + '-folder'} required value={settings.receive_dir} onChange={event => update('receive_dir', event.target.value)} />
              <button className="button secondary" type="button" onClick={() => void chooseFolder()}><FolderOpen size={16} aria-hidden="true" /> Browse</button>
            </div>
          </div>
        )}
        <div className="settings-row">
          <label className="settings-copy" htmlFor={ids + '-trust'}>Auto-accept trusted devices</label>
          <div className="settings-trust-actions">
            {saved.trusted.length > 0 && <button className="button secondary small" type="button" onClick={() => setManageTrusted(true)}>Manage</button>}
            <input id={ids + '-trust'} className="setting-toggle" type="checkbox" role="switch" checked={settings.trust_enabled}
              onChange={event => update('trust_enabled', event.target.checked)} />
          </div>
        </div>
        <div className="settings-row">
          <span className="settings-copy" id={ids + '-theme'}>Theme</span>
          <fieldset className="settings-appearance" aria-labelledby={ids + '-theme'}>
            {appearances.map(({ icon: Icon, label, value }) => {
              const checked = (draft.theme ?? theme) === value
              return (
                <label className={'appearance-option' + (checked ? ' selected' : '')} key={value}>
                  <input className="sr-only" type="radio" name={ids + '-appearance'} value={value} checked={checked}
                    onChange={() => update('theme', value)} />
                  <Icon size={16} aria-hidden="true" />
                  <span>{label}</span>
                </label>
              )
            })}
          </fieldset>
        </div>
        <div className="settings-actions">
          {error ? <span className="inline-error" role="alert">{error}</span> : <span className="muted" role="status">{feedback}</span>}
          <button className="button primary" type="submit" disabled={!dirty || busy}>{busy ? 'Saving…' : 'Save'}</button>
        </div>
      </form>
      {manageTrusted && (
        <Modal title="Trusted devices" onClose={() => setManageTrusted(false)}>
          <ul className="trusted-list">
            {saved.trusted.map(id => {
              const name = snapshot.devices.find(device => device.id === id)?.name
                ?? snapshot.records.find(record => record.device.id === id)?.device.name
                ?? 'Device ' + id.slice(-6)
              const revoke = !removed.includes(id)
              return (
                <li className="trusted-row" key={id}>
                  <span>{name}</span>
                  <button className="button secondary small" type="button" aria-label={(revoke ? 'Remove ' : 'Restore ') + name} onClick={() => toggleTrusted(id)}>
                    {revoke ? 'Remove' : 'Undo'}
                  </button>
                </li>
              )
            })}
          </ul>
        </Modal>
      )}
    </>
  )
}
