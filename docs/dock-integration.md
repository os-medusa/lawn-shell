# Internal Dock migration

- Existing Dock's pure presentation/motion math and tests are retained, including
  metrics fitting, magnification, drag slots, bounce, visibility slide and
  resting reservation. This is pure math, not a second renderer.
- Exact task and catalogue observations, scope/revision fencing and stable
  pin/running group order. The one-shot reducer distinguishes Pending,
  Unavailable and Confirmed (including genuinely empty). Pending or unavailable
  projections expose no stale tasks or task/launch proposals. A known task on
  another workspace or hidden from the strip still prevents a duplicate launch.
  Nonempty unassociated inventory cannot establish absence for any pin's
  ordinary launch. Minimized rows have exact per-task restore targets.
- Stock Toolkit controls, source strip ordering, running marker, separators
  and exact typed local click proposals. Shared catalogue icons use current
  verified entry/generation and explicit Dock alias, bounded theme lookup and
  stock fallback. No native per-task icon or minimized preview authority.
  Animation math is not yet wired to this view.
- LayerShell bottom/left/right, no keyboard focus; static AlwaysShow reserves
  unmagnified space. Dynamic visibility owns no reservation until an authorized
  compositor policy is available.

## Task roster v3

The pure Shell validator targets the compositor's exact develop snapshot
[5757c9f](https://github.com/os-medusa/lawn-compositor/blob/5757c9f54384757bef04885754a2164df63c7f91/protocols/lawn-toplevel-task-v1.xml).
It checks current owner/manager/list, request cookie, complete live handle/task
inventory, begin/row/done order, bounded rows and successful revision. Ordinary
list/handle/task changes require a new one-shot observation; this is not a
subscription or an action grant. Failure or stale replies cannot enable launch.
The [producer](https://github.com/os-medusa/lawn-compositor/blob/5757c9f54384757bef04885754a2164df63c7f91/src/wayland/protocols/toplevel_task_roster.rs)
always emits an empty `installed_app_id`. The default detached validator
still accepts only an actual complete empty inventory. The opt-in
`ShellModules::admit_observed_dock_scope` route for the supervised native consumer can also
project a complete nonempty roster, using only exact live extension bindings
as task identities. Its bounded declared app-ID suffix follows standalone
Dock's visual grouping convention against the existing shared catalog and
pins, not a claim of installed association. Unmatched tasks retain distinct
non-desktop presentation keys. No window title or app ID authorizes a task
operation or executable. Matching display groups remain visible with exact
per-task proposals, but no nonempty unassociated roster proves an installed
application absent, even if its declared hints do not match the pin. An
ordinary pinned-app click may propose Launch only from a genuine complete
empty inventory or a complete verified-association roster with no matching
task, and the current installed catalog and existing effect gate still apply.
A separate explicit New Instance action would require a distinct reviewed
intent; this route does not implement it.
The existing retained DockCoordinator selects that policy only on successful
new scope admission; its request, cookie and revision high-water marks do not
reset. Ordinary strict admission remains unchanged. Pending/incomplete/stale
observations remain unavailable, not empty.
Prior synthetic reducer and Toolkit fixtures do not qualify this native
route or its still-required authenticated transport and action receipts.

## Missing contracts

A persistent, lifetime-bound extension dispatch registration on GPUI's one
existing Wayland connection is missing from the pinned stock GPUI Fast
0.1.24. This contract was reviewed against Toolkit `72ff3ae`. Standalone Dock's
[local native patch](https://github.com/os-medusa/lawn-dock/blob/c4d265cf2b80c9c160ad440bcfa77785b306bd49/patches/gpui-fast-linux-0.1.24-dock-native.patch)
demonstrates nonblocking guest dispatch after the host read loop and retirement
on window/connection loss; it is not part of the stock runtime. Toolkit's
borrow-scoped SurfaceExtensions cannot supply this persistent registration;
TrustedConnection consumes a separate socket and cannot render there.
The shared client hook must retain host socket ownership and retire guest
objects on revocation, replacement or disconnect. No second connection,
polling reader or raw-pointer lifetime escape.

Authenticated role/session and exact native press/presentation receipts
([#21](https://github.com/os-medusa/lawn-compositor/issues/21)), output identity
and revision ([#15](https://github.com/os-medusa/lawn-compositor/issues/15)),
and canonical installed-app binding
([#22](https://github.com/os-medusa/lawn-compositor/issues/22)) are distinct
requirements. No suffix guess as canonical association, process/PID inference,
ordinary-window fallback or synthetic configure/presentation receipt. Pin/catalogue data remains
in-memory only. Actual accepted/denied operations, drag/drop/launch/trash,
dynamic hide/reveal and exclusive-zone ownership, verified minimized previews,
compositor glass, lock/restart and multi-output acceptance remain unverified.

Sources: standalone Lawn Dock 34de19fb2ebd624425cd6beec36a603be149350d,
pinned Lawn Compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321 (historical
migration references). No changes to standalone Dock, Panel, compositor or
their branches.
