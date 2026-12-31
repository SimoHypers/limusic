import path from 'node:path'
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'

export default defineConfig({
  // Relative, so one build works at limusic.app/ and at the old github.io/limusic/ path.
  base: './',
  plugins: [react(), tailwindcss()],
  // The lyrics server lets only the real site read it from a browser, so `pnpm dev` asks for the page.
  server: { proxy: { '/v1': { target: 'https://lyrics.limusic.app', changeOrigin: true } } },
  // The landing page, the lyrics leaderboard and profiles at /lyrics/, the Listen Together room
  // links at /listen/, the friend links at /friend/, and /privacy/.
  build: {
    rolldownOptions: {
      input: {
        main: 'index.html',
        lyrics: 'lyrics/index.html',
        listen: 'listen/index.html',
        friend: 'friend/index.html',
        privacy: 'privacy/index.html',
      },
    },
  },
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './src'),
    },
  },
})
