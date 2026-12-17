import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// The API serves /v1 and /hooks; in dev we proxy to it. Nothing is loaded from a CDN (air-gapped use).
export default defineConfig({
  plugins: [react()],
  server: { proxy: { '/v1': 'http://127.0.0.1:8080', '/hooks': 'http://127.0.0.1:8080' } },
})
