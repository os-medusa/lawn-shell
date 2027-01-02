# Advisory ordinary UI lifecycle

The native production host seam `ProductionStartup::run_with_session_bus`
accepts **the caller's existing, independently verified user-session D-Bus
connection**. A unique name alone does not prove that it is the user bus.
It retains
one foreground observation task in the startup lifetime; it creates no bus
connection or service name. A callback receives one read-only
`AdvisoryLifecycle` reader. This is a prerequisite for the external host,
not the host's role admission or a new session controller.

The task subscribes to the existing DisplayConfig1 lifecycle invalidation
and exact service-owner changes before reading the unique owner. It reads
`GetOrdinaryUiLifecycle` on that unique owner and rechecks ownership. An
independent GPUI observation supplies the literal instance/seat pair from
its actual render connection. Unknown, mismatched, stale, disconnected
and invalidated observations are withdrawn; a re-read is triggered by
an actual notification or native lifetime event (at most one additional
later-turn attempt after a failed read). No polling.

Consumers must read current and recheck the exact observation on use.
If startup or geometry observation is canceled during D-Bus match
registration, the already-started registration settles on the same
connection's executor and its returned stream is dropped. This avoids
leaking a match registration on the caller's shared bus; it is not a
second listener or application event loop. During setup all already-active
signal streams drain only a bounded number of ready messages per poll;
pending registration and owner verification are also polled every turn.
Setup completion with an undrained event budget fails conservatively.
Dropping the sole lifecycle reader also terminates its retained observer
task through the existing channel's closure. The independently pinned geometry
transport refuses terminal owner changes and preserves pre-read geometry
hints for its caller's existing gate.
The reader also rejects a locally observed closed state of the same
D-Bus connection without waiting for the foreground task to process it.
This cannot detect remote events not yet delivered to the connection.
These public labels and coarse advisory status are **not authentication,
session scope, role admission, input, presentation, or readiness**; all
independent authoritative host contracts remain necessary. An observed
invalidation retires the old publication; a new observation never makes
an earlier token current again.

The executable's native no-argument path negotiates the scoped manager on
the supervised GPUI renderer. It does not construct a user D-Bus connection,
attach this advisory observer, or turn its labels into role or session proof.
The stock executable lacks this native startup path.
