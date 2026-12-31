# Launcher integration

The launcher model, search, categories, favorites, dormant ordering/folders and
navigation/geometry/drag/indicator are ported from the existing
lawn-launcher at `543924e46a8a50b5faa59fe6758534d07fefe81b`, not rewritten
as a separate application. The pure module does not own a process, event
loop, compositor, files, D-Bus service or activation authority.

## View mapping

Reuse the shared Lawn Toolkit theme, labels, buttons, icon-name resolution,
search input and text shaping. Follow the existing Launcher `ui.rs` layout:
Classic has a search/header and categories/favorites sidebar with a paged
application grid; FullScreen uses the source grid, page indicator and folder
overlay. Use `metrics.rs::classic_placement` and `fullscreen_margins` only
with verified work-area and Dock geometry. The current normal-window behavior
is not an integration solution; a native shell surface must not appear as an
ordinary active application. Actual focus, input, configure and frame receipts
remain required before launch actions or drag targets become authoritative.
Use the actual current render snapshot and StableSelection identity, not a
stale positional index. Keep the source global search and locale comparator
hook; Unicode fallback is not a claim of exact ICU search.

## Missing integration facts

- The existing Launcher/Dock invocation and the pinned compositor
  `src/shell/launchpad/launchpad/service.rs` Show/Hide/Toggle behavior need an
  exclusive owner/handoff, no parallel legacy service. Do not change those
  repositories or invent an IPC schema. The selected style/placement, active
  output and actual Dock anchor must come from the trusted host.
- Share the actual installed desktop registry with other Shell modules without
  a second event loop or full duplicate registry. Supply complete ordered
  filtered catalog snapshots and exact entry revisions. On failure withhold
  launch authority while keeping dormant layout. Resolve current native
  locale, desktop visibility, bundle handling and exact entry identity there.
- Preserve the existing standalone Launcher layout/preferences via a reviewed
  storage handoff and existing `src/config.rs` codec (layout/home path,
  optimistic revisions and exclusive writer); the compatible local config codec is ported with directory locking and
  optimistic byte/identity CAS. Production writes remain disabled until the
  legacy writer handoff; synthetic temporary-directory tests only. Folder and favorites layout is local state.
- Activation: typed one-shot current visible leaf/entry request only.
  The native adapter must verify actual current session, frame/input serial
  and installed entry revision before delegating to the existing desktop
  launcher or verified Bundle handler. The pure gate neither parses Exec nor
  launches a process; no raw command, arbitrary file path, inherited token,
  or shell execution. Desktop acceptance and handler dispatch follow source
  separate status semantics; unknown sends never trigger automatic retry.
- Launch completion is exact request-bound. It can clear a new-app marker
  after a local reflow only when current catalog/context remains exact, and
  must never close a replacement view or apply an old-session receipt.
  Native launch truth, focus and real desktop rendering remain unverified.

Source provenance: original Cutefish BSD-3-Clause notice and Lawn launcher
adaptations retained in module headers; existing `LICENSES/Cutefish-BSD-3-Clause.txt`
is byte-identical to lawn-launcher LICENSE. The folder geometry file preserves
its Sacha Grandcolas/Medusa OS contributor notices. MIT license retained in LICENSES/Medusa-MIT.txt for the config codec;
no MIT catalog or standalone provider/process code has been imported.

The internal GPUI view is now present as synthetic stock Toolkit projection:
Classic and FullScreen composition, current stable selection and typed local
intent callbacks are tested using TestPlatform. No ordinary/native host
window, application launch, native hit-region or receipt is manufactured.
