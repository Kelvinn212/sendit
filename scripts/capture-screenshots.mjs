import { mkdtemp, mkdir, readFile, rm, truncate, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright'
import { preview } from 'vite'

const root = fileURLToPath(new URL('..', import.meta.url))
const output = resolve(root, 'docs/screenshots')
const mebibyte = 1024 ** 2
const files = [
  { name: 'Field Notes.pdf', size: 962 * 1024 },
  { name: 'Coastline.mov', size: 146 * mebibyte, active: true },
  { name: 'Contact Sheet.zip', size: 11 * mebibyte },
  { name: 'Color Study.png', size: 3 * mebibyte },
]
const devices = [
  { id: 'mac', name: 'MacBook Pro', platform: 'macos', pin: false },
  { id: 'phone', name: 'iPhone', platform: 'ios', pin: false },
  { id: 'pixel', name: 'Pixel 9', platform: 'android', pin: false },
]
const views = [
  { filename: 'desktop-dark.png', width: 760, height: 780, theme: 'dark', platform: 'macos', target: 'iPhone' },
  { filename: 'desktop-light.png', width: 760, height: 780, theme: 'light', platform: 'macos', target: 'iPhone' },
  { filename: 'mobile-dark.png', width: 390, height: 844, theme: 'dark', platform: 'ios', target: 'MacBook Pro' },
]

async function capture(browser, origin, port, source, view) {
  const context = await browser.newContext({
    viewport: { width: view.width, height: view.height },
    deviceScaleFactor: 2,
    colorScheme: view.theme,
    reducedMotion: 'reduce',
    locale: 'en-US',
  })
  const transfers = new Map()
  let resumeActive
  const activeHeld = new Promise(resolve => { resumeActive = resolve })
  await context.addInitScript(controlPort => {
    window.__TAURI_INTERNALS__ = {
      invoke: async command => {
        if (command !== 'bootstrap') throw new Error('Unexpected capture command: ' + command)
        return { port: controlPort, key: 'screenshot-fixture' }
      },
    }
  }, port)
  await context.route(origin + '/api/**', async route => {
    const request = route.request()
    const pathname = new URL(request.url()).pathname
    switch (pathname) {
      case '/api/snapshot':
        return route.fulfill({ json: {
          me: { id: 'local', name: view.platform === 'ios' ? 'iPhone' : 'Studio Mac', platform: view.platform, pin: false },
          devices: view.platform === 'ios' ? devices.filter(device => device.id !== 'phone') : devices,
          records: [],
          settings: { alias: 'Sendit', theme: view.theme, receive_dir: '/Downloads/Sendit', trusted: [], trust_enabled: false },
        } })
      case '/api/events':
        return route.fulfill({ contentType: 'text/event-stream', body: 'data: ready\n\n' })
      case '/api/offers': {
        const { id, item } = request.postDataJSON()
        const sample = files.find(file => file.name === item.name)
        if (!sample || !item.sha256 || item.size !== sample.size) {
          throw new Error('Sendit did not submit the expected sample file')
        }
        transfers.set(id, sample)
        return route.fulfill({
          json: {
            phase: 'accepted',
            offset: sample.active ? Math.ceil(sample.size * 0.68) : 0,
            speed: sample.active ? 19 * mebibyte : 0,
          },
        })
      }
      default: {
        const sample = transfers.get(pathname.split('/').at(-1))
        if (!sample || request.method() !== 'PUT') {
          throw new Error('Unexpected capture request: ' + pathname)
        }
        if (sample.active) await activeHeld
        const offset = Number(request.headers()['x-sendit-offset']) + Number(request.headers()['x-sendit-length'])
        return route.fulfill({
          json: { phase: offset >= sample.size ? 'complete' : 'accepted', offset, speed: 19 * mebibyte },
        })
      }
    }
  })

  const page = await context.newPage()
  try {
    await page.goto(origin)
    const target = page.getByRole('button', { name: view.target, exact: true })
    await target.click()
    const picker = page.locator('input[type="file"]:not([webkitdirectory])')
    await picker.setInputFiles(source.slice(0, 3))
    await page.getByRole('button', { name: 'Send', exact: true }).click()
    await page.waitForFunction(samples => samples.every(([name, progress]) =>
      document.querySelector('[role="progressbar"][aria-label="' + name + '"]')?.getAttribute('aria-valuenow') === progress
    ), [[files[0].name, '100'], [files[1].name, '68'], [files[2].name, '100']])
    await picker.setInputFiles(source[3])
    await page.getByRole('progressbar', { name: files[3].name }).waitFor()
    await page.evaluate(async () => {
      document.activeElement?.blur()
      await document.fonts.ready
    })
    await page.mouse.move(0, 0)
    await page.screenshot({ path: join(output, view.filename), animations: 'disabled', caret: 'hide' })
    console.log('Captured ' + view.filename)
  } finally {
    resumeActive()
    await context.unrouteAll({ behavior: 'ignoreErrors' })
    await context.close()
  }
}

async function compose(browser) {
  const desktop = (await readFile(join(output, 'desktop-dark.png'))).toString('base64')
  const mobile = (await readFile(join(output, 'mobile-dark.png'))).toString('base64')
  const page = await browser.newPage({ viewport: { width: 1152, height: 810 }, deviceScaleFactor: 2 })
  await page.setContent([
    '<!doctype html><meta charset="utf-8"><title>Sendit showcase</title><style>',
    '*{box-sizing:border-box}body{margin:0;background:#ededee;color:#bcbcc0}',
    'main{height:810px;display:flex;align-items:center;justify-content:center;gap:49px}',
    '.desktop{width:632px;overflow:hidden;background:#0c0c0d;border:1px solid #333336;border-radius:15px}',
    '.titlebar{height:28px;display:flex;align-items:center;justify-content:center;position:relative;background:#242425;font:600 11px system-ui;letter-spacing:.02em}',
    '.controls{position:absolute;left:11px;display:flex;gap:5px}.controls b{width:7px;height:7px;border-radius:50%;border:1px solid #626264;background:#434345}',
    '.phone{position:relative;width:285px;padding:9px 6px 12px;border:1px solid #363638;border-radius:28px;background:#161617}',
    '.phone img{border-radius:19px}.phone::after{content:"";position:absolute;width:55px;height:2px;bottom:5px;left:calc(50% - 27.5px);border-radius:4px;background:#747477}',
    'img{display:block;width:100%;height:auto}</style><main>',
    '<section class="desktop"><div class="titlebar"><span class="controls"><b></b><b></b><b></b></span>Sendit</div>',
    '<img alt="Sendit desktop app" src="data:image/png;base64,' + desktop + '"></section>',
    '<section class="phone"><img alt="Sendit mobile app" src="data:image/png;base64,' + mobile + '"></section></main>',
  ].join(''))
  await page.evaluate(() => Promise.all(Array.from(document.images, image => image.decode())))
  await page.screenshot({ path: join(output, 'hero-showcase.png') })
  await page.close()
  console.log('Captured hero-showcase.png')
}

const temp = await mkdtemp(join(tmpdir(), 'sendit-showcase-'))
let browser
let server
try {
  await mkdir(output, { recursive: true })
  const source = await Promise.all(files.map(async file => {
    const path = join(temp, file.name)
    await writeFile(path, Buffer.alloc(0))
    await truncate(path, file.size)
    return path
  }))
  server = await preview({ root, configFile: false, preview: { host: '127.0.0.1', port: 0, strictPort: true } })
  const { port } = server.httpServer.address()
  browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE || undefined })
  for (const view of views) await capture(browser, 'http://127.0.0.1:' + port, port, source, view)
  await compose(browser)
} finally {
  await browser?.close()
  await server?.close()
  await rm(temp, { recursive: true, force: true })
}
