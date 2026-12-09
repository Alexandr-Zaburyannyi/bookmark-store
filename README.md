# bookmark-store

A local library of the bookmarks from every browser on this machine. It reads Chromium-family
and Firefox-family profiles, merges a link saved in several places into one entry, and can
publish folders back to the browsers you choose.

## Development

- `pnpm install`: install the frontend dependencies.
- `pnpm tauri dev`: run the desktop app. Sync runs on launch, so this can write to closed browsers.
- `pnpm lint` and `pnpm build`: lint and build the frontend.
- `cd src-tauri && cargo test`: run the Rust unit tests.

Built with Tauri 2, React 19, Mantine 9 and SQLite. Linux is the platform this is developed and
tested on.
