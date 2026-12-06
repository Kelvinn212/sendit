import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwind from '@tailwindcss/vite'

const host = process.env.TAURI_DEV_HOST

export default defineConfig({
  plugins: [react(), tailwind()],
  server: { host: host || 'localhost', port: 5173, strictPort: true },
  clearScreen: false,
})
