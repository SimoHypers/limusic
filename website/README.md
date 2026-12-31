# Limusic website

Static site (Vite + React + Tailwind), deployed to GitHub Pages at https://limusic.app (custom domain, DNS on Cloudflare) by .github/workflows/website.yml on every push to master touching website/.

```bash
pnpm install
pnpm dev      # local dev
pnpm build    # outputs dist/
```

`/lyrics/` is a second page: the Limusic Lyrics leaderboard, and a contributor's profile at `/lyrics/?u=<handle>`. It reads the lyrics server's public endpoints, the real ones under `pnpm dev` too. To run it against a local server, start that server with `WEB_ORIGINS=http://localhost:5173` and run `VITE_LYRICS_URL=http://127.0.0.1:<port> pnpm dev`.

## The look

The project's banner grown into a site: full-width fields of one flat color, large type, and the lime slice.

- A section is a `.field` with one of `.crimson`, `.ink`, `.lime` or `.pulp` (`src/index.css`). Everything on it uses the names those set (`text-text`, `text-dim`, `border-line`, `bg-pop`), so a part can move to another color as it is.
- Headlines go through `Big` in `src/components/Site.tsx`, which also holds the bar, the footer and the buttons.
- The headline's full stop travels (`src/components/Glide.tsx`): it leaves the headline, waits in the corner as the way back to the top, and ends in the footer's wordmark. A page's `h1` gets it through `Big` or `<Dot glide="sans" />`.
- Icons are HugeIcons, outline. Only Discord has a mark of its own, the app's.
- Motion is CSS and the browser's own animations, no library, and all of it stops under reduced motion.
- The wall of covers on the lyrics page is ported from React Bits.
