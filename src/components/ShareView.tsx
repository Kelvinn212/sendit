import { useEffect, useRef, useState, type CSSProperties } from 'react'
import { AnimatePresence, motion } from 'framer-motion'
import { Check, ChevronLeft, ChevronRight, Clipboard, FileText, Laptop, LockKeyhole, MessageSquare, RotateCw, Smartphone, X } from 'lucide-react'
import type { Device, QueueRow } from '../types'
import { copyText, errorMessage } from '../stores/api'
import { droppedFiles, etaLabel, fileType, pickAndroidFolder, sizeLabel, type SelectedFile } from '../stores/files'

export function DeviceIcon({ device, size = 17 }: { device: Device; size?: number }) {
  const Icon = ['ios', 'android'].includes(device.platform) ? Smartphone : Laptop
  return <Icon aria-hidden="true" size={size} strokeWidth={1.65} />
}

export function FileBadge({ name, text }: { name: string; text?: string | null }) {
  return <span className="file-badge" aria-hidden="true">{fileType(name, text != null)}</span>
}

function FolderArt() {
  return (
    <svg className="folder-art" viewBox="0 0 100 78" width="100" height="78" aria-hidden="true">
      <path fill="currentColor" d="M4 19A11 11 0 0 1 15 8h22c4 0 7 1 10 4l7 7h31a11 11 0 0 1 11 11v30a11 11 0 0 1-11 11H15A11 11 0 0 1 4 60V19Z" />
      <path d="M15 32h70" fill="none" stroke="#111111" strokeWidth="2" strokeLinecap="round" />
    </svg>
  )
}

export function NearbyCard({ devices, target, onSelect }: {
  devices: Device[]
  target?: Device
  onSelect: (device: Device) => void
}) {
  const strip = useRef<HTMLElement>(null)
  const [page, setPage] = useState(0)
  const [pageSize, setPageSize] = useState(5)
  const lastPage = Math.max(0, Math.ceil(devices.length / pageSize) - 1)
  const current = Math.min(page, lastPage)

  useEffect(() => {
    const element = strip.current
    if (!element) return
    const observer = new ResizeObserver(([entry]) => {
      const width = entry.contentRect.width
      setPageSize(width < 335 ? 2 : width < 560 ? 3 : 5)
    })
    observer.observe(element)
    return () => observer.disconnect()
  }, [])

  return (
    <section ref={strip} className="nearby-panel" aria-label="Nearby devices">
      {devices.length ? (
        <>
          <ul className="device-list" aria-label="Discovered devices">
            {devices.slice(current * pageSize, (current + 1) * pageSize).map(device => (
              <li key={device.id}>
                <button type="button" className="device-row" title={device.name} aria-pressed={target?.id === device.id}
                  onClick={() => onSelect(device)}>
                  <DeviceIcon device={device} />
                  <span>{device.name}</span>
                  {device.pin && <LockKeyhole size={12} aria-label="PIN required" />}
                </button>
              </li>
            ))}
          </ul>
          {lastPage > 0 && <div className="device-pages">
            <button className="icon-button compact" type="button" aria-label="Previous devices" title="Previous devices"
              disabled={current === 0} onClick={() => setPage(current - 1)}><ChevronLeft size={16} /></button>
            <button className="icon-button compact" type="button" aria-label="Next devices" title="Next devices"
              disabled={current === lastPage} onClick={() => setPage(current + 1)}><ChevronRight size={16} /></button>
          </div>}
        </>
      ) : <p className="nearby-empty" role="status">Searching...</p>}
    </section>
  )
}

function QueueItem({ row, onRetry, onRemove }: {
  row: QueueRow
  onRetry: (row: QueueRow) => void
  onRemove: (key: string) => void
}) {
  const { item, state } = row
  const percentage = state === 'complete' ? 100 : item.size ? Math.min(99, Math.floor(row.offset * 100 / item.size)) : 0
  const status = state === 'preparing' ? 'Preparing' + (row.hashPercent === undefined ? '' : ' ' + row.hashPercent + '%')
    : state === 'waiting' ? 'Waiting for approval'
    : state === 'sending' && row.speed > 0 ? [sizeLabel(row.speed) + '/s', etaLabel(item.size - row.offset, row.speed)].filter(Boolean).join(' · ')
    : state === 'sending' ? 'Sending' : ''
  const meta = [sizeLabel(item.size), item.version ? 'v' + item.version : '', status].filter(Boolean).join(' · ')
  const filename = item.relative || item.name

  return (
    <motion.li initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} className="queue-row">
      <FileBadge name={item.name} text={item.text} />
      <div className="queue-content">
        <strong title={filename}>{filename}</strong>
        {row.error
          ? <small className="queue-error" role="status" title={row.error}>{row.error}</small>
          : <small title={meta}>{meta}</small>}
        <div className="progress-track" role="progressbar" aria-label={item.name} aria-valuemin={0} aria-valuemax={100} aria-valuenow={percentage}>
          <span style={{ width: percentage + '%' }} />
        </div>
      </div>
      <div className="queue-state">
        <span className="percentage">{percentage}%</span>
        {state === 'complete'
          ? <span className="status-circle success" aria-label="Delivered" role="img"><Check size={14} strokeWidth={2.25} /></span>
          : state === 'failed'
            ? <button className="status-circle failure" type="button" aria-label={'Retry ' + item.name} title="Retry" onClick={() => onRetry(row)}>
              <RotateCw size={15} />
            </button>
            : state === 'ready'
              ? <button className="icon-button compact" type="button" aria-label={'Remove ' + item.name} onClick={() => onRemove(row.key)}><X size={16} /></button>
              : <span className="status-circle loading" aria-label="In progress" role="img" />}
      </div>
    </motion.li>
  )
}

export type ShareTab = 'files' | 'text'

export function TransferCard({ tab, onTab, rows, target, text, onText, onFiles, onSend, onRetry, onRemove, onClear, onNotice, android }: {
  tab: ShareTab
  onTab: (tab: ShareTab) => void
  rows: QueueRow[]
  target?: Device
  text: string
  onText: (text: string) => void
  onFiles: (files: SelectedFile[]) => void
  onSend: () => void
  onRetry: (row: QueueRow) => void
  onRemove: (key: string) => void
  onClear: () => void
  onNotice: (message: string) => void
  android?: boolean
}) {
  const files = useRef<HTMLInputElement>(null)
  const folders = useRef<HTMLInputElement>(null)
  const dragLevel = useRef(0)
  const [dragging, setDragging] = useState(false)
  const [packing, setPacking] = useState(false)
  const bytes = new TextEncoder().encode(text).length
  const tooLong = bytes > 32 * 1024
  const hasPayload = tab === 'files' ? rows.some(row => row.state === 'ready') : Boolean(text.trim()) && !tooLong
  const selected = (input: HTMLInputElement) => {
    const picked = Array.from(input.files ?? [])
    if (picked.length) onFiles(picked.map(file => ({ file, relative: file.webkitRelativePath || undefined })))
    input.value = ''
  }

  const selectFolder = async () => {
    if (!android) {
      folders.current?.click()
      return
    }
    setPacking(true)
    try {
      const file = await pickAndroidFolder()
      if (file) onFiles([{ file }])
    } catch (error) {
      onNotice(errorMessage(error))
    } finally {
      setPacking(false)
    }
  }

  return (
    <section className="transfer-panel" aria-label="Transfer" style={{ '--queue-rows': Math.min(rows.length, 4) } as CSSProperties}>
      <div className="transfer-tools">
        {rows.some(row => row.state === 'complete') && (
          <button type="button" className="text-button clear-button" onClick={onClear}>Clear completed</button>
        )}
        <div className="segmented" aria-label="Transfer type">
          <button aria-pressed={tab === 'files'} type="button" onClick={() => onTab('files')}><FileText size={14} /> Files</button>
          <button aria-pressed={tab === 'text'} type="button" onClick={() => onTab('text')}><MessageSquare size={14} /> Text</button>
        </div>
      </div>

      {tab === 'files' ? (
        <div className={'dropzone' + (dragging ? ' dragging' : '')}
          onDragEnter={event => { if (!event.dataTransfer.types.includes('Files')) return; event.preventDefault(); dragLevel.current++; setDragging(true) }}
          onDragOver={event => { if (event.dataTransfer.types.includes('Files')) { event.preventDefault(); event.dataTransfer.dropEffect = 'copy' } }}
          onDragLeave={event => { event.preventDefault(); if (--dragLevel.current <= 0) { dragLevel.current = 0; setDragging(false) } }}
          onDrop={event => {
            event.preventDefault()
            dragLevel.current = 0
            setDragging(false)
            void droppedFiles(event.dataTransfer).then(picked => {
              if (picked.length) onFiles(picked)
              else onNotice('No files in this folder.')
            }).catch(error => onNotice(errorMessage(error)))
          }}>
          <FolderArt />
          <strong>Drop files</strong>
          <div className="drop-actions">
            <button type="button" className="button secondary small" onClick={() => files.current?.click()}>Browse</button>
            <button type="button" className="button quiet small" disabled={packing} onClick={() => void selectFolder()}>{packing ? 'Preparing…' : 'Folder'}</button>
          </div>
          <input hidden ref={files} type="file" multiple onChange={event => selected(event.currentTarget)} />
          <input hidden ref={folders} type="file" multiple {...{ webkitdirectory: '' }} onChange={event => selected(event.currentTarget)} />
        </div>
      ) : (
        <div className="text-composer">
          <label className="sr-only" htmlFor="message">Message</label>
          <textarea id="message" placeholder="Message" value={text} onChange={event => onText(event.target.value)} />
          <div className="composer-bottom">
            <span className={tooLong ? 'danger-text' : 'muted'}>{sizeLabel(bytes)} / 32 KB</span>
            <button className="icon-button compact" type="button" disabled={!text} aria-label="Copy text" title="Copy text" onClick={() =>
              void copyText(text).then(() => onNotice('Copied')).catch(error => onNotice(errorMessage(error)))}>
              <Clipboard size={15} />
            </button>
          </div>
        </div>
      )}

      <ul className="queue" tabIndex={rows.length > 4 ? 0 : undefined} aria-label="Transfer queue" hidden={!rows.length}>
        <AnimatePresence initial={false}>
          {rows.map(row => <QueueItem key={row.key} row={row} onRetry={onRetry} onRemove={onRemove} />)}
        </AnimatePresence>
      </ul>

      <div className="transfer-footer">
        <span className="transfer-target">
          {target
            ? <><DeviceIcon device={target} /><span title={target.name}>{target.name}</span></>
            : <span>Select device</span>}
        </span>
        <button className="button primary send-button" type="button" disabled={!target || !hasPayload} onClick={onSend}>Send</button>
      </div>
    </section>
  )
}
