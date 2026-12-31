# Internal Panel migration

- Source 32 logical px top layer with compositor-selected width, left user /
  app menu and right tray / ordered status / control center / clock strip.
- Revision-bound full menu tree with bounded depth, unique IDs, exact owner and
  revision, visible+enabled ancestor checks and normalized separators. Status
  and tray observations are typed, no guessing unavailable providers.
- Popup lifecycle is incarnation-fenced, waits for genuine close and rejects
  stale creation/retirement. Menu contents use Toolkit controls. No native
  parent/child popup mapping or gesture is fabricated.
- Stock semantic palette and text fallback; no wallpaper sampling/blur,
  icon decoder, fake task or active-window API.
- Calendar UI, date formatting, actual tray registration and service data are
  remaining migration work, not represented as functional features.

## Missing contracts

One supervised shell capability on GPUI's existing Wayland connection;
authenticated seat/session/output lifecycle; genuine configure/present and
input region receipt, actual parent-popup lifetime, exact native press and
visible hit row. Global app-menu and SNI authenticated owner/path/revision
snapshots and migration of existing service ownership without creating a
second watcher. Actual adapters for network, audio, keyboard, battery,
Bluetooth, clock, Control Center, user-power, notifications. Shared App
verified icon and thumbnail resources with exact presentation/teardown
ownership, compositor-supplied appearance/glass, real lock/restart and
multi-output acceptance. No guessed application state, wallpaper sampling,
ordinary-window fallback or synthetic receipt. Calendar and clock formatting are implemented as local synthetic-tested
modules; see panel-calendar.md. Native popup, clock service and locale-
specific ICU skeleton integration remain unverified.

Sources: standalone Lawn Panel 0df756f44a76d6649207ac0d00cee4740ded09c2 and
pinned Lawn Compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321.
No changes to standalone Dock, Panel, compositor or their branches.
