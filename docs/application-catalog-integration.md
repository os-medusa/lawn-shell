# Shared installed application catalog

One verified completed Lawn Toolkit registry observation supplies ordered
entry metadata to Launcher and Dock; the existing descriptor-safe notification
resolver supplies only exact persisted settings key relations. The local
adapter uses one shell-global generation across registry owner replacements,
and applies current data or explicit catalog loss to the existing Launcher
and Dock gates. Notification projection preserves saved mode and, for NoDisplay,
saved label; it never creates settings rows. Panel tray identities remain a
different host observation, not executable IDs.

Toolkit's registry scanner derives suffixless IDs from a relative desktop
entry path (application_registry.rs scan); the descriptor-safe notification
scanner derives the same exact suffixless ID and must attest an equal key; installed_by_id also has a normalized
fallback and path lookup. Neither fallback is proof of another module's
identity. The host must attest the exact canonical source entry and the
registered Dock task/application identity relation (#22). Dock currently
accepts only canonical .desktop identifiers without path separators; Bundle
identity remains unresolved unless this exact relation is supplied. Never
match by suffix guessing, display labels, PID, icon, executable, or path.

The normal host explicitly calls `shell_app::start_application_catalog`
with ordered desktop and bundle roots, exact self-entry IDs, desktop names and
projection locale. The default/dormant App installation still starts no scan.
There is one shell-global Registry owner, installed with the lifetime of the
host through `ShellModules`. GPUI drives the Toolkit service dispatcher’s
pollable epoll fd from a retained foreground task rather than starting a
second event loop or prescribing a polling interval. The owner subscribes
before its initial observation, queues ordered bounded revision markers and
retires itself on queue overflow, readiness/dispatch failure, explicit stop or
App quit. No fallback scanner is launched.

The reusable production process transaction is `shell_startup::ProductionStartup`.
Its preparation captures the ordinary named Wayland route, explicit absolute
session runtime directory, and supplied desktop list before creating GPUI. It
retains the legacy Launcher root precedence: user XDG data home (or
`HOME/.local/share`) first, then ordered absolute `XDG_DATA_DIRS` (including the
private application directory provided by `lawn-session`), with historical
Flatpak/system defaults only if no explicit list exists. Relative/empty list
entries are ignored; first occurrence wins. Bundle roots intentionally use the
existing Toolkit passwd-home/Applications and `/Applications` convention; no
silent '/' home fallback. Collation selects `LC_ALL`, `LC_COLLATE`, `LANG`, then
POSIX `C`, and self exclusions are the two existing Launcher desktop IDs. The
existing `Paths::new`/`load_startup_layout` codec reads the explicit config home
(or `HOME/.config`) without creating files or taking writer authority. Invalid
or unavailable configuration remains an error, not an artificial empty scan.

The transaction transfers this prepared layout into the same App installation
used by dormant callers, checks the actual GPUI named-Wayland route and hands
catalog inputs once to an error-aware owner callback. Registration is not
readiness: the future normal host must retain the actual same-connection
observation and await its current correlated session/output/role facts before
attaching the registry and mounting real surfaces. Terminal synchronous or
asynchronous startup failure records the first result and quits that exact
App; an old failure handle cannot quit a replacement App. No inherited socket,
activation token or second reader is accepted by this route. The legacy
supervised private-FD component route requires its own negotiated adapter.
The normal executable entrypoint remains unavailable until that real host
observer/role ownership transaction is integrated; no standalone runtime or
clock-only ready state is provided. GPUI's existing initial platform failure
can terminate before its App callback, never implying readiness.

Toolkit `72ff3ae` chooses the actual scan language internally through
`DesktopEntry::display_language()` (legacy settings/system locale); the Shell
input language chooses explicit collation only, not a scanner-language
override. The adapter uses source `should_show_in` (including Toolkit’s own
`TryExec` display eligibility policy) for installed display eligibility and compares ordinary desktop ID against the relative path from
the same complete registry observation and explicit root. It never resolves
an arbitrary path, task ID, notification hint or bundle-to-Dock alias. No
notification relation is inferred without its stronger independent source
proof.

Initial, Loading and Partial are invalidation barriers, never complete empty.
The last complete display rows of the same owner remain inert; `current()` and
existing Launcher/Dock launch gates retire the old generation synchronously
on each Toolkit observation, then accept only an exact new Complete. Owner
loss, replacement and malformed or conflicting newer rows retire all cached
Launcher/Dock display metadata (not persistent layouts, favorites or pins).
Without a complete observation the Dock receives an unavailable projection,
not a fabricated complete empty catalog. Only a real Complete with zero rows
represents empty installed data. Existing independent module contexts,
pending receipts, roster and persistent layout/settings remain separate. A
local installed-catalog observation does not grant launch permission, task
action, notification-settings write, session, native input or Panel tray
authority. No application command is copied or executed by this adapter.
