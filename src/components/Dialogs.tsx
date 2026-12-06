import { useEffect, useId, useRef, useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { ArrowDownToLine, File, LockKeyhole, MessageSquare, X } from 'lucide-react'
import { api, errorMessage } from '../stores/api'
import { sizeLabel } from '../stores/files'
import type { Device, TransferRecord } from '../types'

interface ModalProps {
  title: string
  description?: string
  icon?: ReactNode
  onClose: () => void
  children: ReactNode
  className?: string
}

export function Modal({ title, description, icon, children, onClose, className = '' }: ModalProps) {
  const element = useRef<HTMLDialogElement>(null)
  const titleId = useId()
  const descriptionId = useId()

  useEffect(() => {
    const dialog = element.current
    if (!dialog) return
    const previous = document.activeElement
    dialog.showModal()
    dialog.querySelector<HTMLElement>('[data-dialog-focus]')?.focus()
    return () => {
      dialog.close()
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus()
    }
  }, [])

  return createPortal(
    <dialog
      ref={element}
      className={'app-dialog ' + className}
      aria-labelledby={titleId}
      aria-describedby={description ? descriptionId : undefined}
      onCancel={event => { event.preventDefault(); onClose() }}
      onClick={event => {
        if (event.target !== event.currentTarget || !event.detail) return
        const bounds = event.currentTarget.getBoundingClientRect()
        if (event.clientX < bounds.left || event.clientX > bounds.right
          || event.clientY < bounds.top || event.clientY > bounds.bottom) onClose()
      }}
    >
      <div className="dialog-header">
        {icon && <div className="dialog-icon" aria-hidden="true">{icon}</div>}
        <button className="icon-button dialog-close" type="button" aria-label="Close dialog" onClick={onClose}><X size={18} /></button>
        <h2 className="dialog-title" id={titleId}>{title}</h2>
        {description && <p className="dialog-description" id={descriptionId}>{description}</p>}
      </div>
      <div className="dialog-body">{children}</div>
    </dialog>,
    document.body,
  )
}

interface IncomingProps {
  records: TransferRecord[]
  onClose: () => void
  onRefresh: () => void | Promise<void>
}

export function IncomingDialog({ records, onClose, onRefresh }: IncomingProps) {
  const [trusted, setTrusted] = useState<Set<string>>(() => new Set())
  const [resolved, setResolved] = useState<Set<string>>(() => new Set())
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const requests = records.filter(record => !resolved.has(record.id))
  const canAcceptAll = requests.length > 1

  const decide = async (items: { id: string; submit: () => Promise<unknown> }[]) => {
    if (busy) return
    setBusy(true)
    setError('')
    try {
      const responses = await Promise.allSettled(items.map(item => item.submit()))
      setResolved(previous => new Set([...previous, ...items.filter((_, index) => responses[index].status === 'fulfilled').map(item => item.id)]))
      const failure = responses.find(response => response.status === 'rejected')
      if (failure) setError(errorMessage(failure.reason))
      await onRefresh()
    } catch (error) {
      setError(errorMessage(error))
    } finally {
      setBusy(false)
    }
  }

  const transferDecision = (record: TransferRecord, accept: boolean) => ({
    id: record.id,
    submit: () => api.decision(record.id, accept, accept && trusted.has(record.id)),
  })

  return (
    <Modal title="Incoming transfers" icon={<ArrowDownToLine size={20} />} onClose={onClose}>
      <div className="request-list" aria-busy={busy}>
        {requests.map(record => (
          <section className="request-card" key={record.id}>
            <div className="request-top">
              <div className="request-icon">{record.item.text ? <MessageSquare size={20} aria-hidden="true" /> : <File size={20} aria-hidden="true" />}</div>
              <div>
                <strong>{record.item.name}</strong>
                <p className="muted">From {record.device.name} · {sizeLabel(record.item.size)}</p>
                {record.item.relative && <p className="muted request-path">{record.item.relative}</p>}
              </div>
            </div>
            {record.trustable && (
              <label className="request-trust">
                <input
                  type="checkbox"
                  disabled={busy}
                  checked={trusted.has(record.id)}
                  onChange={event => {
                    const checked = event.target.checked
                    setTrusted(previous => {
                      const next = new Set(previous)
                      if (checked) next.add(record.id)
                      else next.delete(record.id)
                      return next
                    })
                  }}
                />
                Trust this device
              </label>
            )}
            <div className="request-actions">
              <button className="button secondary" type="button" disabled={busy} onClick={() => void decide([transferDecision(record, false)])}>Decline</button>
              <button className="button primary" type="button" disabled={busy} onClick={() => void decide([transferDecision(record, true)])}>Accept</button>
            </div>
          </section>
        ))}
      </div>
      {error && <p className="inline-error" role="alert">{error}</p>}
      <div className="dialog-actions">
        <button className="button secondary" type="button" onClick={onClose}>{requests.length ? 'Close' : 'Done'}</button>
        {canAcceptAll && <button className="button primary" type="button" disabled={busy} onClick={() => void decide(requests.map(record => transferDecision(record, true)))}>Accept all</button>}
      </div>
    </Modal>
  )
}

interface PinProps {
  device: Device
  onSubmit: (pin: string) => void | Promise<void>
  onClose: () => void
}

export function PinDialog({ device, onSubmit, onClose }: PinProps) {
  const [pin, setPin] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)

  return (
    <Modal
      title={'PIN for ' + device.name}
      icon={<LockKeyhole size={21} />}
      onClose={onClose}
    >
      <form onSubmit={async event => {
        event.preventDefault()
        if (pin.length !== 4 || busy) return
        setError('')
        setBusy(true)
        try { await onSubmit(pin) } catch (error) { setError(errorMessage(error)) }
        finally { setBusy(false) }
      }}>
        <label className="field">
          Four-digit PIN
          <input
            data-dialog-focus
            type="password"
            name="device-pin"
            inputMode="numeric"
            autoComplete="off"
            maxLength={4}
            value={pin}
            onChange={event => setPin(event.target.value.replace(/\D/g, '').slice(0, 4))}
            required
          />
        </label>
        {error && <p className="inline-error" role="alert">{error}</p>}
        <div className="dialog-actions">
          <button className="button secondary" type="button" onClick={onClose}>Cancel</button>
          <button className="button primary" type="submit" disabled={pin.length !== 4 || busy}>Continue</button>
        </div>
      </form>
    </Modal>
  )
}
