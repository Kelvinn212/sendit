import { ArrowDownLeft, ArrowUpRight, Check, Copy, ExternalLink, FolderOpen, Share2, X } from 'lucide-react'
import { api, copyText, errorMessage } from '../stores/api'
import { etaLabel, sizeLabel } from '../stores/files'
import type { TransferRecord } from '../types'
import { FileBadge } from './ShareView'

interface HistoryProps {
  records: TransferRecord[]
  canReveal?: boolean
  onNotice: (notice: string) => void
}

const timeFormat = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' })

export function HistoryView({ records, canReveal = true, onNotice }: HistoryProps) {
  const visible = records.filter(record => record.phase !== 'pending')
  return (
    <section className="panel history-panel" aria-label="Transfer history">
      {visible.length === 0 ? <p className="history-empty">No transfers</p> : (
        <ul className="history-list">
          {visible.map(record => {
            const { item, device, phase } = record
            const received = record.direction === 'received'
            const complete = phase === 'complete'
            const declined = phase === 'declined'
            const label = item.relative || item.name
            const percent = complete ? 100 : Math.min(99, Math.floor(record.offset * 100 / Math.max(1, item.size)))
            const speed = record.speed > 0 ? sizeLabel(record.speed) + '/s' : ''
            const eta = etaLabel(item.size - record.offset, record.speed)
            const status = [percent + '%', speed, eta].filter(Boolean).join(' · ')
            const metadata = [device.name, sizeLabel(item.size), item.version && 'v' + item.version].filter(Boolean).join(' · ')
            const DirectionIcon = received ? ArrowDownLeft : ArrowUpRight
            const text = complete ? item.text : null
            const openFile = (reveal: boolean) => void api.open(record.id, reveal).catch(error => onNotice(errorMessage(error)))
            return (
              <li className="history-row" key={record.id}>
                <FileBadge name={item.name} text={item.text} />
                <div className="history-content">
                  <strong title={label}>{label}</strong>
                  <small><DirectionIcon size={13} aria-hidden="true" /><span className="sr-only">{received ? 'Received from ' : 'Sent to '}</span>{metadata}</small>
                  {text != null && <div className="history-text">{text}</div>}
                  {phase === 'accepted' && (
                    <>
                      <small>{status}</small>
                      <div className="progress-track" role="progressbar" aria-label={item.name} aria-valuenow={percent}>
                        <span style={{ width: percent + '%' }} />
                      </div>
                    </>
                  )}
                </div>
                <div className="history-actions">
                  <time dateTime={new Date(record.created).toISOString()}>{timeFormat.format(record.created)}</time>
                  <div>
                    {complete && <span className="history-status success" role="img" aria-label="Complete" title="Complete"><Check size={15} aria-hidden="true" /></span>}
                    {declined && <span className="history-status failed" role="img" aria-label="Declined" title="Declined"><X size={15} aria-hidden="true" /></span>}
                    {text != null && (
                      <button className="icon-button" type="button" title="Copy message" aria-label="Copy message"
                        onClick={() => void copyText(text).then(() => onNotice('Copied')).catch(error => onNotice(errorMessage(error)))}>
                        <Copy size={16} aria-hidden="true" />
                      </button>
                    )}
                    {record.can_open && (
                      <>
                        <button className="icon-button" type="button" title={canReveal ? 'Open file' : 'Share file'}
                          aria-label={(canReveal ? 'Open ' : 'Share ') + item.name} onClick={() => openFile(false)}>
                          {canReveal ? <ExternalLink size={16} aria-hidden="true" /> : <Share2 size={16} aria-hidden="true" />}
                        </button>
                        {canReveal && (
                          <button className="icon-button" type="button" title="Reveal in folder" aria-label={'Reveal ' + item.name + ' in folder'} onClick={() => openFile(true)}>
                            <FolderOpen size={16} aria-hidden="true" />
                          </button>
                        )}
                      </>
                    )}
                  </div>
                </div>
              </li>
            )
          })}
        </ul>
      )}
    </section>
  )
}
