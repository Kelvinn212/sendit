const limit = 1024 * 1024
const utf8 = new TextDecoder()

function binaryPlist(bytes: Uint8Array) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const end = bytes.length - 32
  const integer = (start: number, length: number) => {
    if (length < 1 || length > 8 || start < 0 || start + length > bytes.length) throw new Error('Invalid property list')
    let value = 0
    for (let index = start; index < start + length; index++) value = value * 256 + bytes[index]
    if (!Number.isSafeInteger(value)) throw new Error('Invalid property list integer')
    return value
  }
  const offsetSize = bytes[end + 6]
  const refSize = bytes[end + 7]
  const count = integer(end + 8, 8)
  const root = integer(end + 16, 8)
  const table = integer(end + 24, 8)
  const object = (ref: number) => {
    const offset = integer(table + ref * offsetSize, offsetSize)
    if (ref >= count || offset < 8 || offset >= table) throw new Error('Invalid property list object')
    const type = bytes[offset] >> 4
    let length = bytes[offset] & 15
    let start = offset + 1
    if (length === 15) {
      if (bytes[start] >> 4 !== 1) throw new Error('Invalid property list length')
      const width = 2 ** (bytes[start] & 15)
      length = integer(start + 1, width)
      start += 1 + width
    }
    return { type, length, start }
  }
  const string = (ref: number) => {
    const { type, length, start } = object(ref)
    if (type === 5 || type === 7) return utf8.decode(bytes.subarray(start, start + length))
    if (type === 6 && length <= 1024) {
      let result = ''
      for (let index = 0; index < length; index++) result += String.fromCharCode(view.getUint16(start + index * 2))
      return result
    }
    return ''
  }
  const dict = object(root)
  if (dict.type !== 13 || dict.length > 4096) return undefined
  const fields = new Map<string, string>()
  for (let index = 0; index < dict.length; index++) {
    const key = string(integer(dict.start + index * refSize, refSize))
    if (key === 'CFBundleShortVersionString' || key === 'CFBundleVersion') {
      fields.set(key, string(integer(dict.start + (dict.length + index) * refSize, refSize)))
    }
  }
  return fields.get('CFBundleShortVersionString') || fields.get('CFBundleVersion')
}

function xmlPlist(bytes: Uint8Array) {
  const root = new DOMParser().parseFromString(utf8.decode(bytes), 'application/xml')
  const keys = Array.from(root.querySelectorAll('plist > dict > key'))
  const value = (key: string) => keys.find(element => element.textContent === key)?.nextElementSibling?.textContent
  return value('CFBundleShortVersionString') || value('CFBundleVersion')
}

function axmlVersion(bytes: Uint8Array) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const u16 = (offset: number) => view.getUint16(offset, true)
  const u32 = (offset: number) => view.getUint32(offset, true)
  if (u16(0) !== 3) {
    const manifest = new DOMParser().parseFromString(utf8.decode(bytes), 'application/xml').documentElement
    return manifest.getAttributeNS('http://schemas.android.com/apk/res/android', 'versionName')
  }
  let string = (_index: number) => ''
  for (let start = u16(2); start + 8 <= bytes.length;) {
    const type = u16(start)
    const header = u16(start + 2)
    const size = u32(start + 4)
    if (size < 8 || start + size > bytes.length) return undefined
    if (type === 1) {
      const count = u32(start + 8)
      const short = (u32(start + 16) & 0x100) !== 0
      const base = start + u32(start + 20)
      const indexes = start + header
      string = (index: number) => {
        if (index >= count) return ''
        let offset = base + u32(indexes + index * 4)
        if (short) {
          offset += bytes[offset] & 0x80 ? 2 : 1
          const more = bytes[offset] & 0x80
          const length = more ? ((bytes[offset] & 0x7f) << 8) + bytes[offset + 1] : bytes[offset]
          offset += more ? 2 : 1
          return utf8.decode(bytes.subarray(offset, offset + length))
        }
        let length = u16(offset)
        offset += 2
        if (length & 0x8000) {
          length = (length & 0x7fff) * 65536 + u16(offset)
          offset += 2
        }
        return new TextDecoder('utf-16le').decode(bytes.subarray(offset, offset + length * 2))
      }
    }
    if (type === 0x102 && string(u32(start + 20)) === 'manifest') {
      const first = start + 16 + u16(start + 24)
      const width = u16(start + 26)
      const count = u16(start + 28)
      for (let index = 0; index < count && width >= 20; index++) {
        const attribute = first + index * width
        if (attribute + 20 > start + size) break
        if (string(u32(attribute + 4)) !== 'versionName') continue
        const raw = u32(attribute + 8)
        if (raw !== 0xffffffff) return string(raw)
        if (bytes[attribute + 15] === 3) return string(u32(attribute + 16))
      }
      return undefined
    }
    start += size
  }
}

async function boundedDirectory(file: File) {
  const tail = new DataView(await file.slice(-65_557).arrayBuffer())
  for (let offset = tail.byteLength - 22; offset >= 0; offset--) {
    if (tail.getUint32(offset, true) === 0x06054b50 && offset + 22 + tail.getUint16(offset + 20, true) === tail.byteLength) {
      return tail.getUint32(offset + 12, true) <= 8 * limit
    }
  }
  return false
}

export async function readPackageVersion(file: File) {
  const kind = file.name.toLowerCase().split('.').at(-1)
  try {
    if ((kind !== 'ipa' && kind !== 'apk') || !await boundedDirectory(file)) return undefined
    const { BlobReader, ZipReader } = await import('@zip.js/zip.js')
    const reader = new ZipReader(new BlobReader(file), { useWebWorkers: false })
    try {
      for await (const entry of reader.getEntriesGenerator()) {
        if (entry.directory || entry.uncompressedSize > limit || entry.compressedSize > limit) continue
        const match = kind === 'apk' ? entry.filename === 'AndroidManifest.xml' : /^Payload\/[^/]+\.app\/Info\.plist$/.test(entry.filename)
        if (!match) continue
        const buffer = new Uint8Array(entry.uncompressedSize)
        let written = 0
        await entry.getData(new WritableStream<Uint8Array>({
          write(chunk) {
            if (written + chunk.length > buffer.length) throw new Error('Package metadata exceeds its declared size')
            buffer.set(chunk, written)
            written += chunk.length
          },
        }), { useWebWorkers: false })
        const value = kind === 'apk' ? axmlVersion(buffer) : utf8.decode(buffer.subarray(0, 8)) === 'bplist00' ? binaryPlist(buffer) : xmlPlist(buffer)
        return value?.trim().replace(/[\u0000-\u001f\u007f]/g, '').slice(0, 28) || undefined
      }
    } finally {
      await reader.close()
    }
  } catch {
    return undefined
  }
}
