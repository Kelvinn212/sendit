export interface Device {
  id: string
  name: string
  platform: string
  pin: boolean
}

export interface Item {
  name: string
  size: number
  sha256?: string | null
  text?: string | null
  relative?: string | null
  version?: string | null
}

export type Phase = 'pending' | 'accepted' | 'declined' | 'complete'

export interface Progress {
  phase: Phase
  offset: number
  speed: number
}

export interface TransferRecord extends Progress {
  id: string
  item: Item
  device: Device
  direction: 'received' | 'sent'
  created: number
  can_open: boolean
  trustable: boolean
}

export interface Settings {
  alias: string
  receive_dir: string
  theme: 'system' | 'light' | 'dark'
  trust_enabled: boolean
  trusted: string[]
}

export interface Snapshot {
  me: Device
  devices: Device[]
  records: TransferRecord[]
  settings: Settings
}

export type QueueState = 'ready' | 'preparing' | 'waiting' | 'sending' | 'complete' | 'failed'

export interface NativeArchive {
  id: string
  name: string
  size: number
}

export interface QueueRow {
  key: string
  id: string
  item: Item
  file?: File | NativeArchive
  device?: Device
  state: QueueState
  offset: number
  speed: number
  hashPercent?: number
  error?: string
  errorCode?: number
  pin?: string
}
