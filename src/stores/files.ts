import { invoke } from '@tauri-apps/api/core'
import type { NativeArchive } from '../types'
import { sha256 } from '@noble/hashes/sha2.js'
import { bytesToHex } from '@noble/hashes/utils.js'

export const CHUNK = 4 * 1024 * 1024

export function newId() {
  const bytes = crypto.getRandomValues(new Uint8Array(16))
  bytes[6] = (bytes[6] & 0x0f) | 0x40
  bytes[8] = (bytes[8] & 0x3f) | 0x80
  const hex = bytesToHex(bytes)
  return [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join('-')
}

export function hashChunk(bytes: ArrayBuffer) {
  return bytesToHex(sha256(new Uint8Array(bytes)))
}

export function pickAndroidFolder() {
  return invoke<NativeArchive | null>('pick_android_folder')
}

export function readChunk(file: File | NativeArchive, offset: number) {
  const end = Math.min(offset + CHUNK, file.size)
  return file instanceof File
    ? file.slice(offset, end).arrayBuffer()
    : invoke<ArrayBuffer>('read_android_archive', { id: file.id, offset, length: end - offset })
}

export function releaseArchive(file?: File | NativeArchive) {
  if (file && !(file instanceof File)) void invoke('remove_android_archive', { id: file.id }).catch(console.error)
}

export async function hashFile(file: File | NativeArchive, progress: (percent: number) => void) {
  const digest = sha256.create()
  for (let offset = 0; offset < file.size; offset += CHUNK) {
    digest.update(new Uint8Array(await readChunk(file, offset)))
    progress(Math.min(100, Math.floor((offset + CHUNK) * 100 / file.size)))
  }
  return bytesToHex(digest.digest())
}

export interface SelectedFile {
  file: File | NativeArchive
  relative?: string
}

async function walk(entry: FileSystemEntry, prefix = ''): Promise<SelectedFile[]> {
  if (entry.isFile) {
    const file = await new Promise<File>((resolve, reject) => (entry as FileSystemFileEntry).file(resolve, reject))
    return [{ file, relative: prefix ? prefix + file.name : undefined }]
  }
  if (!entry.isDirectory) return []
  const reader = (entry as FileSystemDirectoryEntry).createReader()
  const files: SelectedFile[] = []
  while (true) {
    const children = await new Promise<FileSystemEntry[]>((resolve, reject) => reader.readEntries(resolve, reject))
    if (!children.length) return files
    for (const child of children) files.push(...await walk(child, prefix + entry.name + '/'))
  }
}

export async function droppedFiles(data: DataTransfer): Promise<SelectedFile[]> {
  const items = Array.from(data.items).filter(item => item.kind === 'file')
  const entries = items.map(item => item.webkitGetAsEntry?.())
  const files = Array.from(data.files)
  if (!entries.some(Boolean)) return files.map(file => ({ file }))
  const selected = await Promise.all(entries.map((entry, index) => {
    if (entry) return walk(entry)
    return files[index] ? [{ file: files[index] }] : []
  }))
  return selected.flat()
}

export function sizeLabel(size: number) {
  if (size < 1024) return size.toLocaleString() + ' B'
  const units = ['KB', 'MB', 'GB', 'TB', 'PB']
  const unit = Math.min(units.length - 1, Math.floor(Math.log(size) / Math.log(1024)) - 1)
  const amount = size / 1024 ** (unit + 1)
  return amount.toLocaleString(undefined, { maximumFractionDigits: amount >= 100 ? 0 : 1 }) + ' ' + units[unit]
}

export function etaLabel(remaining: number, speed: number) {
  const seconds = Math.ceil(remaining / speed)
  if (!Number.isFinite(seconds) || seconds < 1) return ''
  if (seconds < 60) return seconds + 's left'
  const minutes = Math.ceil(seconds / 60)
  return minutes < 60 ? minutes + 'm left' : Math.floor(minutes / 60) + 'h ' + minutes % 60 + 'm left'
}

export function fileType(name: string, isText = false) {
  const extension = name.includes('.') ? name.split('.').at(-1)!.toLowerCase() : ''
  if (isText) return 'TXT'
  if (['zip', 'rar', '7z', 'gz', 'tar', 'bz2', 'xz'].includes(extension)) return 'ZIP'
  if (extension === 'apk') return 'APK'
  if (extension === 'ipa') return 'IPA'
  if (['mp4', 'avi', 'mkv', 'mov', 'webm', 'm4v'].includes(extension)) return extension.toUpperCase()
  if (['png', 'jpg', 'jpeg', 'gif', 'webp', 'heic', 'avif', 'svg', 'tiff'].includes(extension)) return 'IMG'
  if (extension === 'pdf') return 'PDF'
  return /^[a-z0-9]{1,4}$/.test(extension) ? extension.toUpperCase() : 'FILE'
}
