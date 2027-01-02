# Notification integration contracts

Requirements for the future integration, not a new wire protocol. Lawn Shell
is one restartable process and shared Toolkit/Wayland runtime. The compositor
retains window management, input, outputs, rendering and secure presentation.
No compositor, Dock, Panel or Lawn Auth changes are proposed in this repository.
Compositor reference: `3b2dad0c87e13a240acd3f4da1e8bd651538a321`;
Toolkit reference: `72ff3aef2aeddcdf82417314af0b2746384b4415`, stock GPUI Fast 0.1.24.
For a build, use the exact Toolkit revision in its generated or retained
`Cargo.lock`.
The optional [native frame feedback adapter](native-frame-presentation.md)
is disabled by default and has no production host. Its content-only consumer
passed a disposable [hosted Sway probe](https://github.com/os-medusa/lawn-shell/actions/runs/52999248489/job/164101002658)
with real Wayland feedback and synthetic host facts. That result is not a
complete authenticated configure, input or secure-presentation receipt.

## 1. Notification service and storage ownership

- The reviewed compositor main [`384f249`](https://github.com/os-medusa/lawn-compositor/commit/384f24991a75d17f6428cd6e7796ddfe544499a7)
  does not instantiate the legacy notification owner in its canonical native
  startup. The startup graph goes through [`RuntimeBuilder`](https://github.com/os-medusa/lawn-compositor/blob/384f24991a75d17f6428cd6e7796ddfe544499a7/src/core/runtime.rs#L35-L51),
  [`SessionRuntime`](https://github.com/os-medusa/lawn-compositor/blob/384f24991a75d17f6428cd6e7796ddfe544499a7/src/core/session_runtime.rs#L277-L306)
  and [`SessionServicesRuntime`](https://github.com/os-medusa/lawn-compositor/blob/384f24991a75d17f6428cd6e7796ddfe544499a7/src/core/session_services_runtime.rs#L230-L298).
  [#17](https://github.com/os-medusa/lawn-compositor/issues/17) is a closed scope
  decision, not a request for a compositor storage manager.
- Source inspection cannot certify the running installed session. The actual
  supervisor must verify the sole current notification owner before startup.
  No legacy service or settings path is consulted, migrated or imported.
- Only after actual session/owner handoff may Shell acquire both
  `org.freedesktop.Notifications` and its Lawn-owned settings service
  `ru.medusium.lawn.Notification1` at `/ru/medusium/lawn/Notification`, without
  replacement or queueing. Roll back partial acquisition before opening storage.
  The production host does not yet call `NotificationService::open` or attach
  a notification presentation owner.
- Keep the existing history/settings codec and cooperative writer lease through
  worker completion, including cancellation and disconnect. The fixed paths
  under the Toolkit-selected user home are
  `.config/medusium/ru.medusium.lawn.Notification.conf`,
  `.config/medusium/ru.medusium.lawn.Notification.history.json` and
  `.cache/medusium/ru.medusium.lawn.Notification.images`. Never load, copy,
  rename or prune another desktop's files. Lease/revision checks coordinate
  participating Lawn Shell owners, not arbitrary external writers.
- On unexpected ownership or persistence loss, stop admission and publication,
  close surfaces, preserve uncertain data, and do not replay or force takeover.

## 2. Authenticated session and lock lifecycle

- A trusted producer must expose the current active session/user identity and
  authority incarnation, with ordered session generation and revision.
  States: unknown, active-unlocked, locking, locked, unlocking and inactive.
  Only active-unlocked permits notification presentation or actions.
- An initial snapshot, authority change, disconnect, lock transition or session
  replacement must invalidate the old admission. Unlock requires a confirmed
  active-unlocked observation and a fresh output snapshot; no hidden banner
  replay or automatic center reopening.
- The compositor must enforce secure presentation/input during a transition
  independently of Shell, including if Shell is stalled or has crashed.
  Shell must immediately revoke its previous UI/input rights on observation.
- The existing ScreenSaver `GetActive` / `ActiveChanged` reports blocked
  state, not this complete lifecycle. Wayland connectivity, a layer role,
  app ID, UID, environment or login hints alone do not establish it.
- Shell's `Controller`, `Owner`, `Admission`, `SessionStamp` and `FramePin`
  are local fencing/projection types, not authentication or a wire protocol.
  The authenticated external producer, transport and access policy are open.

## 3. Output, LayerShell frame and resource lifecycle

- Provide ordered output facts for the exact current session: stable native
  output identity, logical usable work area including panel reservations,
  scale and transform. A supported native adapter must verify the mapping
  to the actual GPUI display. Removal, reconfiguration or owner change
  invalidates prior geometry; do not infer mapping from a display name.
- Bind a nonreused native surface incarnation and actual window identity to
  its exact role, output and locally prepared frame. Banners are top-right,
  nonreserving and keyboard-none; center is explicitly opened, with
  on-demand keyboard only. No normal-window fallback or global input capture.
- Expose evidence of actual LayerShell configure, applied output/scale/size,
  the exact committed and presented content frame, and its installed input
  region. A request, local measured Stack, GPUI visibility or synthetic
  screenshot is not a receipt. In GPUI Fast 0.1.24 the next-frame callback
  runs before the subsequent draw/present and cannot establish this alone.
- The receipt must bind the exact admission/frame/content and surface/window
  incarnation; stale receipts cannot enable input or timers. Physical surface
  loss invalidates its frames, while withdrawing an old frame cannot kill
  a newer incarnation. Revoke on loss before awaiting storage workers.
- Measure and render from one immutable thumbnail snapshot. Keep all
  pending/configured/retired owners tracked. Release resources only after
  exact view/frame/window teardown; no unregistered view may retain pixels.
  Deduplicate image IDs and release through the shared App, never Arc counts.

## 4. User actions and center input

- Opening the center needs an explicit trusted user interaction/anchor.
  Its open state suppresses banners separately from lock. Closing, Escape,
  outside click and physical loss require native focus/input evidence;
  passive banners must not take keyboard focus.
- Authorize actions only for current configured visible banner keys and
  generations, with the displayed non-default actions and the default card
  action. History remains inert. Center row operations use the exact current
  history generation and visible membership, not arbitrary stale indexes.
- Collapsed group clear must arm and explicitly confirm the canonical current
  group from an actually visible trigger. A newly rendered confirmation
  needs its own genuine frame/control receipt. The local one-shot
  `GroupClearReview` verifies the exact current collapsed target; it does
  not authorize queued deletion. The serial worker must still revalidate the
  current center admission, scoped lifecycle and history generation before
  mutation. Ordinary row removal must not admit arbitrary hidden rows.
  The current local UI only dismisses the lead row; focused Escape is
  fixture-tested, not live input validation.
- DND and persistence changes use current settings and acknowledge only
  committed effects. Emit each causal close/action/settings signal once.
  Never infer sender identity from rendering metadata or load untrusted
  image/URI paths. Do not advertise optional unsupported capabilities.

## 5. Alignment with Lawn Auth (open)

Before enabling live Shell, agree on one session/security contract with Lawn
Auth and the session supervisor: identity, authority incarnation, lock/unlock and active-session lifecycle,
revocation/acknowledgment ordering, output mapping, secure input handoff, and
restart/disconnect semantics. Decide who produces and consumes each trusted
fact. Neither Shell nor Auth should independently assert another authority's
state. No new privileged API, authentication scheme or wire names are assumed.

## Verification gates

| Evidence | Required outcome |
| --- | --- |
| Pure model / fake clock | Sender isolation, actions, DND/Off, urgency, replacement, expiry, grouped history and stale generations. |
| Isolated D-Bus | Both-name arbitration/rollback and restart, sender ownership, disconnect; private Channel fixtures pass. The fixture-owned `dbus-daemon` migration test passed [1/1 on hosted Linux](https://github.com/os-medusa/lawn-shell/actions/runs/52976778998/job/164025873896) at `303b6f2` (synthetic data only). Local sandbox still blocked; deployed legacy-writer handoff and native Lawn presentation remain unverified. |
| Synthetic storage | Legacy fields, durable rename and parent sync before cleanup, lease across epochs, bounded images, stale revisions and no legacy prune. |
| GPUI fixtures / offscreen rendering | Actual measured stack, themed widgets and controls, inert markup/peeks, thumbnails and exact local asset lifecycle; not live presentation. |
| Hosted headless Wayland content-feedback fixture | Exact real output/committed frame presentation, content-only adapter result and stale native-surface isolation passed [on disposable Sway](https://github.com/os-medusa/lawn-shell/actions/runs/52999248489/job/164101002658). Host owner/session/configure epochs remain synthetic; no notification surface, input or action admission. |
| Authorized desktop acceptance on a supported installed session | Legacy writer absence or handoff, authenticated lock/output transitions, valid configure/present/input/teardown receipts, real hotplug and closure, no focus theft, shell restart preserving compositor and applications. |

The final gate is outstanding. The executable must not claim production
notification ownership or show live notification content until it passes.
Implementation of other Shell modules may proceed independently; their live
activation remains subject to their own verified integration contracts.
