# Calendar and clock projection

The exact standalone Lawn Panel MonthCalendar model and four source tests are
ported from 0df756f44a76d6649207ac0d00cee4740ded09c2. The revisioned local
controller fences stale selection callbacks, limits date selection to the
current visible six-week grid, and preserves user selection across midnight.
The Toolkit grid uses explicit civil dates and Locale, source Monday-first
geometry and today marker, no native popup creation or second runtime.

The original pure clock presentation takes explicit civil datetime and
caller-owned Locale; it does not itself read clocks or start timers. Exact source
fallback pattern supports date/seconds and 12/24-hour display. Native-locale
uses Toolkit pattern formatting; the default feature build uses deterministic
English date names and ASCII time. The next tick
delay is computed from an explicit seconds/millisecond observation. Original locale-dependent ICU skeleton
generation is not yet available in the shared Toolkit, so full localized
format parity remains open; no separate dynamic ICU loader is added.

jiff 1.1.1 is already locked and enabled by Toolkit. The new explicit root
dependency uses default-features=false and std; the GUI feature enables the
same Jiff system timezone/zoneinfo operations for the live clock. No new crate,
service or lockfile entry is added.

## Live Panel clock content

The existing foreground host creates one `Entity<LivePanelClock>` for
its admitted Panel lifetime. `LiveClockConfig` takes the current
`ClockPreferences`, Toolkit `Locale`, and either the system-local timezone
or an explicit verified zone already supplied by the host. The
`from_settings` helper projects the original `MenuBar/ShowClockDate` and
`MenuBar/ShowClockSeconds` keys from its already-loaded Settings object
(native-locale supplies the regional 12/24-hour choice; otherwise the
existing 24-hour fallback). No second settings owner, storage writer,
watcher, App, Wayland connection, popup or surface is introduced.

The clock immediately samples the shared GPUI executor's UTC wall time,
uses Jiff to resolve civil local time, and owns a cancellable GPUI task
until the next actual second/minute boundary. The System route honors
Jiff 1.1.1's process-global five-minute system timezone cache; an actual
timezone-change/resume observation that needs immediate fresh timezone
correctness must provide the host's freshly observed `ClockZone::Explicit`
via `reconfigure`. Calling `refresh_now` or reconfiguring System samples
wall time immediately, but does not invalidate that system timezone cache. It resamples wall time
instead of incrementing a counter, draws attention only to changed text
or civil date, and keeps the current calendar date available. The host
may submit current preference/timezone observations with `reconfigure`
or an existing clock/resume observation with `refresh_now`. An unknown
zone withdraws content rather than pretending UTC is local; the next
boundary can retry. The existing Panel content can use `text` or
`presentation` with the shared strip. The host owns any calendar input,
placement and output lifecycle, and must `retire` the clock at withdrawal;
late/cancelled timer epochs cannot resurrect this instance.

This is reusable production content/lifetime code, not an alternate
standalone preview or complete Panel activation. Actual host binding,
native popup, locale skeleton parity and desktop/hardware acceptance
remain outside this change.
