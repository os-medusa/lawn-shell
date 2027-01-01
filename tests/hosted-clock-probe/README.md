# Disposable passive clock content control

This opt-in test uses the existing private startup guard and shared Lawn App host.
It is **not** Lawn's regular startup, a universal shell preview, or authority
to create a real session's panel. Sway is only the disposable CI compositor;
the actual product target is Lawn.

The isolated server has exactly one 800 × 600 output at integer scale 1.
The test-only root requests that actual selected display, a Bottom-layer
800 × 32 top/left/right anchored strip, an exclusive zone of zero, no keyboard
interactivity and an empty input region before its first draw. It does not
use the production Panel window options or occupy an incumbent desktop.

The real Toolkit clock view renders explicit civil UTC fixture values
12:34 → same minute (no explicit clock notify) → 12:35 (changed presentation).
The same-minute observation does not claim zero compositor/backend redraws.
The root's Toolkit feedback is correlated with its independently sampled
current pin, display, viewport and native surface; configure supersession
allows at most eight new attempts per minute, not reusing a receipt.
Afterward the presentation retires once; a held native observation and later
civil-time observation are inapplicable; the actual root is destroyed.

The independent checker requires two current native presentation events
backed by committed acknowledged 800 × 32 LayerShell configure and an
exact selected-output sync_output. It also checks the input region, layer,
anchors and zero reservation on every mapped commit, the sequence of changed
and unchanged observations, and destruction. This fixed diagnostic requires
the chosen output and role to stay live from selection until deliberate
retirement, without a committed null detach after the first map. Display
errors, unexpected role closure and selected output removal/release invalidate
the proof. Every configure event advances the observed configure generation.
Wayland's received events can be logged in a batch before their handlers run;
an ack can consume an earlier pending observed event and supersedes older
pending events. A commit under that acknowledged geometry can be legitimate
even when a newer configure awaits processing, but only the latest observed,
acknowledged and actually committed generation and buffer attachment can earn
a current presentation receipt. Duplicate/unknown/ambiguous acks cannot.
At retirement the existing empty-input reassertion may commit retained
contents,
and final unmap/cleanup is allowed, but no new buffer submission or feedback
request may follow retirement; late results cannot earn credit.

The host/harness does not read
user locale, timezone, personal settings, D-Bus or install any service or grant.
Native root feedback is not a pixel/glyph/scanout or physical GPU measurement.

The existing hosted-content-probe workflow builds the same opt-in binary and
runs the established 96 × 96 fixture first, unchanged, then this control.
Run the clock wire-checker synthetic regressions via
`python3 -B tests/hosted-clock-probe/test_trace_checker.py -v`.
For the actual hosted control the workflow runs
`bash tests/hosted-clock-probe/run.sh /path/to/opt-in/lawn-shell tests/hosted-clock-probe/check_trace.py /path/to/logs`
in a clean environment. This launches only one disposable independent headless
server and two bounded diagnostic processes. A real native test requires
the pinned presentation overlay; synthetic checker passes are not native evidence.
