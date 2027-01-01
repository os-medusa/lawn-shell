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

In native startup the Panel can sample the existing SNI watcher through
`ShellModules::panel_snapshot`, on the session bus already supplied by its host.
It requests only registration and visual metadata, from the current unique
owners. It does not register a host, create a watcher, activate items,
open menus, or migrate the old watcher. A timed-out/failed observation is
distinct from a valid empty tray; stale results must be ignored. This
reader has one optional signal subscription: install it before the first read,
then call `changed` to discard outdated reads on watcher-owner, roster, or
current-item changes. On a terminal hint, retire the reader rather than
retrying. No subscription starts until requested by the Panel host. This
does not establish native input or that a Panel frame was presented.

The local `PanelSnapshot` owner takes the externally observed Session and
aggregate revision, the non-tray source facts, and exact current tray read.
It binds immutable matching rows and artwork only to a caller-supplied
FramePin. Source replacement/accepted invalidation withdraws the preceding
snapshot and callbacks. This is not the native role/session host or a
presentation receipt; the host must retire the scope and remove the
corresponding native surfaces/input on actual role loss.

Tray watcher migration remains [Shell/session-owned](https://github.com/os-medusa/lawn-compositor/issues/24#issuecomment-8254631319).
On a private fixture bus, keep a client from the target KStatusNotifierItem
package and a separate caller-path item running across watcher release to
unowned, then acquisition. Verify fresh registrations, exact current
sender/path and removal of stale rows, with one watcher and no application
restart. The pinned [KDE client](https://github.com/KDE/kstatusnotifieritem/blob/953a8070c0772bf4e6420dd5a4b3ad5efcb75dd0/src/kstatusnotifieritem.cpp#L949-L974)
explicitly re-registers on unowned-to-owned; its handler has no explicit
nonempty-to-nonempty owner-change branch. Qualify direct replacement separately
only if proposed. The pinned [Lawn watcher](https://github.com/os-medusa/lawn-compositor/blob/384f24991a75d17f6428cd6e7796ddfe544499a7/src/shell/menubar/status_notifier_watcher.rs#L183-L205)
distinguishes service-name and caller-path registration. This is deferred
acceptance, not deployed compatibility or current ownership evidence.

Sources: standalone Lawn Panel 0df756f44a76d6649207ac0d00cee4740ded09c2 and
pinned Lawn Compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321.
No changes to standalone Dock, Panel, compositor or their branches.
