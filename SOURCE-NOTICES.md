# Source provenance

Lawn Shell is licensed under GPL-3.0-only. The initial notification migration is
based on `os-medusa/lawn-compositor` at commit
`3b2dad0c87e13a240acd3f4da1e8bd651538a321` (tree
`cf858cd31a54412032ba88456b4d3de5b2caa835`), specifically the notification
modules under `src/shell/notification/`. Original Cutefish BSD-3-Clause terms
are retained in `LICENSES/Cutefish-BSD-3-Clause.txt`.

The historical Lawn Compositor `SOURCE-NOTICES.txt` attributes the notification
files to the following original notice. It does not reassign authorship of
the Rust port or later Lawn work:

> Copyright 2026 Reion Wong <reionwong@gmail.com>
>
> Use of this source code is governed by a BSD-style license that can be
> found in the LICENSE file.

Lawn Toolkit is a separately licensed dependency from the `main` branch of
`os-medusa/lawn-toolkit`. A generated `Cargo.lock` records the exact revision
for a build; releases retain that lock with the source identity and digest.
It is not tracked in the source checkout. Shell does not
depend on or compile the compositor source tree.

The source `src/shell/notification/centre_card_content.rs` additionally carries
the historical notice:

> Copyright 2026 Reion Wong <reionwong@gmail.com>
>
> SPDX-License-Identifier: BSD-3-Clause

The Cutefish BSD license applies to its original contributions; the combined
Shell work retains the GPL-3.0-only license.

## Launcher

The pure launcher model and geometry/interaction modules under
`src/launcher/` are adapted from os-medusa/lawn-launcher
`543924e46a8a50b5faa59fe6758534d07fefe81b` (`src/model.rs`,
`metrics.rs`, `navigation.rs`, `folder.rs`, `drag.rs`, `indicator.rs`).
The launcher LICENSE (BSD-3-Clause, Copyright 2026 Reion Wong) is
byte-identical to the retained `LICENSES/Cutefish-BSD-3-Clause.txt`.
The launcher upstream THIRD_PARTY_NOTICES identifies original Cutefish
windowed `b9331feaf41b332672d4f0d4302056552a5a8323`, FullScreen
`1140e1204f21f9ba75d1221a5c87db1da2d8cf66` and Lawn port
`86927660c7290623300d660774ddb15ef24648cd`. The folder geometry source
retains its original Copyright 2026 Sacha Grandcolas and Medusa OS
contributors. New local launch-request fencing remains GPL-3.0-only.

The original category glyph artwork, translated labels and category-button,
Classic sidebar/compact-picker, search-field style and measured EmptyFavorites
presentation are reused from standalone launcher `3c38bfe0fbce4ace05423070df918e8dc3c51b69`,
`src/ui.rs` (source-identical to the earlier `543924e` source). The artwork
table is in `src/launcher/category.rs`; the view retains the shared Toolkit App,
model, exact local intent pins and host lifecycle. No standalone provider,
process, window creator, or independent appearance watcher is imported.
Original BSD-3-Clause terms and attribution above remain in force.

## Clipboard history

The pure clipboard history codec/picker and subsequent local-store modules
under `src/clipboard_history/` are adapted from the pinned compositor
`3b2dad0c87e13a240acd3f4da1e8bd651538a321`, specifically
`src/shell/clipboard/{clipboard_store,clipboard_monitor,clipboard_history,clipboard_picker_view}.rs`.
Original Copyright 2026 Reion Wong and the BSD-3-Clause terms retained in
`LICENSES/Cutefish-BSD-3-Clause.txt` apply to their original contributions.
New local validation and model fencing remain GPL-3.0-only.

## Screenshot UI

Source reference: lawn-compositor `3b2dad0c87e13a240acd3f4da1e8bd651538a321`.
Screenshot UI and geometry adapted from
`src/shell/screenshot/{screen_capture,capture_overlay,capture_toolbar,capture_settings}.rs`
and original Cutefish corresponding C++ sources. License notice: Copyright
2026 Reion Wong; use of this source code is governed by the BSD-style
license in `LICENSES/Cutefish-BSD-3-Clause.txt`. Combined Lawn Shell code
GPL-3.0-only.
Basename spelling/collision ordinal and generic safe result wording also follow
`src/shell/screenshot/{recording_owner,native_runtime,capture_notifier}.rs` at that
same revision; the local GPL-3.0-only naming helper does not copy file allocation,
I/O, capture, notification delivery or activation authority.

## Dock

Dock models and presentation were developed from the standalone Lawn Dock
snapshot `34de19fb2ebd624425cd6beec36a603be149350d` and pinned Lawn
Compositor `3b2dad0c87e13a240acd3f4da1e8bd651538a321`.
The standalone Dock `src/presentation.rs` is ported from
`c4d265cf2b80c9c160ad440bcfa77785b306bd49`, including its monotonic
magnifier timing and hold/resume behavior. Its algorithm, tests and original
source notice are retained (BSD-3-Clause,
Copyright 2026 Reion Wong <reionwong@gmail.com>).
The independent Dock repository's MIT notice is retained in
`LICENSES/Medusa-MIT.txt`.

Read-only v3 roster validation follows `protocols/lawn-toplevel-task-v1.xml`
and `src/wayland/protocols/toplevel_task_roster.rs` from lawn-compositor develop
`5757c9f54384757bef04885754a2164df63c7f91` (protocol Copyright 2026 Lawn contributors,
BSD-3-Clause; notice retained). The local GPL-3-only adapter validates existing
one-shot observation events; it does not copy compositor runtime, create a
Wayland connection or confer native task/launch authority.


## Panel

Panel models and view composition are adapted from standalone Lawn Panel
`0df756f44a76d6649207ac0d00cee4740ded09c2` and the pinned compositor
`src/shell/menubar/` sources. The independent Panel repository's MIT
notice is retained in `LICENSES/Medusa-MIT.txt`. Historical
`panel_strip.rs` and `application_menu.rs` source attribution:
Copyright 2026 Reion Wong <reionwong@gmail.com>, BSD-3-Clause; original
terms in `LICENSES/Cutefish-BSD-3-Clause.txt`.

`src/panel/bar.rs` (geometry, appearance and source geometry tests) and
`src/panel/panel_strip.rs` (native GPUI strip and entries) are copied from
standalone os-medusa/lawn-panel `17cb4b3fa1664d4f4e1242086a50847a1a20bd6b`,
`src/bar.rs` and `src/panel_strip.rs`. Their original BSD-3-Clause notice
(Copyright 2026 Reion Wong) is retained. The Palette enum from its
`src/lib.rs` retains the MIT notice (Copyright (c) 2026 Medusa OS
contributors). The existing source licenses are unchanged. Shell supplies
the shared host's current paint, theme and admission state; the standalone
process, settings watcher and native connection are not copied.

## Panel calendar and clock

The standalone Lawn Panel MonthCalendar model and tests (src/calendar_model.rs, MIT) are ported from prior source snapshot 0df756f44a76d6649207ac0d00cee4740ded09c2; retained MIT notice in LICENSES/Medusa-MIT.txt. Clock fallback pattern from src/clock_format.rs, original source notice: Copyright 2026 Reion Wong <reionwong@gmail.com>, BSD-style terms retained in LICENSES/Cutefish-BSD-3-Clause.txt.

`src/panel/calendar_view.rs` adapts the original `CalendarView::render`
from lawn-panel `17cb4b3fa1664d4f4e1242086a50847a1a20bd6b`, `src/calendar.rs`
(MIT, Medusa OS contributors). The original grid, paint, and month/date
controls retain source geometry; Shell owns the fenced local intents and
popup/clock lifetime. The retained MIT license applies to its source.

## Launcher configuration

The internal Launcher config codec is adapted from lawn-launcher
543924e46a8a50b5faa59fe6758534d07fefe81b, src/config.rs.
Copyright (c) 2026 Medusa OS contributors, MIT. The exact upstream
license is retained once in LICENSES/Medusa-MIT.txt, identical to the
standalone Dock and Panel MIT text. No production I/O before the
legacy writer handoff.

## Control Center

State, source composition and Toolkit presentation under
src/control_center/ are adapted from pinned Lawn Compositor
3b2dad0c87e13a240acd3f4da1e8bd651538a321, src/shell/controlcenter/
and source service observations. Original Reion Wong copyright
and Cutefish BSD-3-Clause conditions are retained in
LICENSES/Cutefish-BSD-3-Clause.txt. New local interaction fencing
and independent shell composition remain GPL-3.0-only.

### Shared installed application projection

The shared registry adapter and foreground owner follow the reviewed Lawn Toolkit
`72ff3aef2aeddcdf82417314af0b2746384b4415` ApplicationRegistry observation,
EventLoop readiness and desktop entry semantics, lawn-launcher `543924e46a8a50b5faa59fe6758534d07fefe81b` and
lawn-dock `34de19fb` catalog adapters, plus the existing descriptor-safe
notification settings resolver. `src/catalog_runtime.rs` and the local
projection are GPL-3.0-only integration code; no registry scanner, process
launch code, or external identity guessing is copied.
`src/shell_startup.rs` is new local GPL-3.0-only startup integration, preserving
the original Launcher user/system XDG root precedence and collation choices
(reference `f995796cc854313271f74624aa1cb93cc513f188`, `src/catalog.rs`), and using the existing MIT-derived
read-only layout codec; no standalone scanner or process launcher is imported.

### Screenshot toolbar artwork

The six capture/record screen/window/selection SVGs in
src/screenshot_ui/icons/ are exact files from the pinned compositor
3b2dad0c87e13a240acd3f4da1e8bd651538a321 data/shell/.
No external resources or screen pixels are included. The original
Cutefish BSD-3-Clause attribution above applies.

## OSD

Floating and attached OSD state and view geometry follow pinned Lawn
Compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
src/shell/osd/{osd,level_track}.rs and data/shell/ artwork.
The eight exact SVG files in src/osd/assets/ retain the original
Copyright 2026 Reion Wong and Cutefish BSD-3-Clause terms in
LICENSES/Cutefish-BSD-3-Clause.txt. No external image, device or
screen content is loaded by the view.

Launcher local typed menu is adapted from lawn-launcher
`543924e46a8a50b5faa59fe6758534d07fefe81b`, `src/ui.rs::menu_rows/menu_action`.
Original Cutefish BSD-3-Clause notice and Lawn adaptations retained as above.
No desktop link, native launch, Dock or filesystem authority is introduced.

Launcher local drag transaction is adapted from lawn-launcher
`543924e46a8a50b5faa59fe6758534d07fefe81b`,
`src/ui.rs::{drag_target,update_drag,reorder_to,drag_timeout,drop_active}`.
Original source attribution retained as above. No native pointer capture,
surface, installed entry, file or activation authority is introduced.

Launcher bounded GIO terminal observer follows lawn-launcher
`543924e46a8a50b5faa59fe6758534d07fefe81b`, `src/catalog.rs::wait_gio_request`
and `src/ui.rs` five-second wait. Existing typed LaunchRequest/LaunchReceipt
gate remains the sole local completion owner. Actual GIO/Bundle adapter is
unwired: exact native activation grant and re-resolved installed entry
identity remain required (#16/#21/#22). No process, path, token, retry or kill.

Shared installed-app icon references use source Launcher/Dock identity
relations and Lawn Toolkit's pinned `ui/icon.rs::ThemeIcon` and icon theme
resolution/cache. No icon files or theme artwork copied; embedded fallback
glyphs are the existing Toolkit resources. Pure name admission follows the
same conservative syntax as this project's notification icon admission.

Clipboard bounded image preview follows original Reion Wong
`clipboard_picker_images.rs` at the pinned lawn-compositor source
`3b2dad0c87e13a240acd3f4da1e8bd651538a321`. Existing Cutefish BSD attribution
retained as above; no actual clipboard or native image transfer is owned.

Optional native-locale clipboard recorded-time formatting follows
`clipboard_history.rs::title` from the same pinned compositor source and
existing Toolkit DateTime/Locale services; no new clock or filesystem owner.

Launcher folder overlay composition is adapted from lawn-launcher
`543924e46a8a50b5faa59fe6758534d07fefe81b`, src/ui.rs folder UI, retaining
the original source attribution and license described above.

Control Center power review, privacy usage and symbolic artwork follow pinned
Lawn Compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
and existing Lawn Toolkit controls. The 13 control-center symbolic SVGs are derived from the original
light assets; their geometry is retained, metadata stripped and static
paint mapped to currentColor. Original Copyright 2026 Reion Wong and
Cutefish BSD-3-Clause terms retained in LICENSES/Cutefish-BSD-3-Clause.txt. No live power action or sensor service
is authorized by these local projections or views.

Panel bounded StatusNotifierItem projection follows lawn-panel
`0df756f44a76d6649207ac0d00cee4740ded09c2` `src/tray.rs`
including Passive visibility, attention icon/pixmap fallback and network ARGB
to straight RGBA selection. Copyright (c) 2026 Medusa OS contributors, MIT;
retained `LICENSES/Medusa-MIT.txt`. No new watcher, owner, icon file lookup
or native action authority.

Launcher page and cell motion are adapted from lawn-launcher
`543924e46a8a50b5faa59fe6758534d07fefe81b`, `src/motion.rs` and
`src/cell_motion.rs` (original Cutefish windowed b9331fe/fullscreen 1140e
and Lawn Rust port 86927660 as noted upstream). Original BSD-3-Clause
notice retained. Pure measured-coordinate/monotonic caller animation only;
high-rate sample count bounded, backward input rejected. No native capture,
global input, activation or process authority.

Launcher search uses the same scalar ICU CaseMapper.simple_fold and explicit
Toolkit Locale/Collator semantics as lawn-launcher
`543924e46a8a50b5faa59fe6758534d07fefe81b` `src/catalog.rs::{contains,locale}`.
The host supplies language explicitly; no environment reads or new registry
owner or dependency.

Launcher local wheel proposal follows lawn-launcher
`543924e46a8a50b5faa59fe6758534d07fefe81b`, `src/ui.rs::wheel` GPUI value120
normalization and `src/motion.rs::wheel` source 120-unit accumulation/settle.
Exact current view/scope pin, one pending target until newer observed frame,
no native input receipt, launch, actual capture or process.

Panel tray visual binding follows lawn-panel `0df756f44a76d6649207ac0d00cee4740ded09c2`
`src/panel.rs::tray_image` and `src/bar.rs`, using the existing shared Toolkit
ImageView and strict application theme-icon cache. Original MIT notice retained
in `LICENSES/Medusa-MIT.txt`. Absolute paths are never accepted. Source tint
awaits actual host appearance; raw pixmap colors preserved. No live SNI watcher,
service registration, native input authority, or claim of GPU cache retirement.

Launcher local SearchSession follows lawn-launcher
`543924e46a8a50b5faa59fe6758534d07fefe81b`,
`src/ui.rs::{new,apply_query,flush_query,select_category}`, including the
150 ms input debounce and origin/category restoration. Original BSD
attribution retained above. Local exact-frame drafts do not grant native
input, launch, storage or timer ownership.

The production Dock strip layout and painter in `src/dock/{strip_layout,strip_paint}.rs`
reuse standalone Lawn Dock `c4d265cf2b80c9c160ad440bcfa77785b306bd49` `src/{dock_layout,dock_view}.rs`.
The Medusa MIT and original Cutefish BSD-3-Clause notices above apply, including
the running-dot AA strip adapted from Cutefish Toolkit `75e3245d`
`src/ui/smooth_rectangle.cpp`. `src/dock/assets/{launchpad,application-missing}.svg`
are the exact standalone Dock SVGs from Cutefish compositor
`b9331feaf41b332672d4f0d4302056552a5a8323`, `data/shell/`.
The local GPL-3.0-only adapter reuses the shared catalog and icon service;
no standalone process, native previews or task/launch/material authority is
copied. Host-owned frame preparation and hit targets are not native receipts.
