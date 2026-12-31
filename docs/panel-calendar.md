# Calendar and clock projection

The exact standalone Lawn Panel MonthCalendar model and four source tests are
ported from 0df756f44a76d6649207ac0d00cee4740ded09c2. The revisioned local
controller fences stale selection callbacks, limits date selection to the
current visible six-week grid, and preserves user selection across midnight.
The Toolkit grid uses explicit civil dates and Locale, source Monday-first
geometry and today marker, no native popup creation or second runtime.

Clock input is an explicit civil datetime with a caller-owned Locale; no
system clock, timezone detection or actual timer is invoked. Exact source
fallback pattern supports date/seconds and 12/24-hour display. Native-locale
uses Toolkit pattern formatting; the default feature build uses deterministic
English date names and ASCII time. The next tick
delay is computed from an explicit seconds/millisecond observation, and is a
proposal for the one shared host timer. Original locale-dependent ICU skeleton
generation is not yet available in the shared Toolkit, so full localized
format parity remains open; no separate dynamic ICU loader is added.

jiff 1.1.1 is already locked and enabled by Toolkit. The new explicit root
dependency uses default-features=false and std, preserving the existing graph;
no additional package or service dependency. Actual native popup binding,
clock observation, preference adapter, locale skeleton contract and desktop
acceptance remain unverified.
