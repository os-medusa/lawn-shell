# Clipboard history integration

Lawn Shell owns one clipboard-history store, its search/picker and presentation.
The compositor owns actual selection, seat/session policy and delivery. The
reviewed compositor [`384f249`](https://github.com/os-medusa/lawn-compositor/commit/384f24991a75d17f6428cd6e7796ddfe544499a7)
canonical native startup does not create the legacy history owner. This does
not establish the state of a running installation.

- The original [history constructor](https://github.com/os-medusa/lawn-compositor/blob/384f24991a75d17f6428cd6e7796ddfe544499a7/src/shell/clipboard/clipboard_history.rs#L248-L293)
  starts the history store and monitor independently of D-Bus publication.
  Shell/session migration must verify absence or drain any actual old
  holder, coordinate a single writer across replacement, and preserve the
  existing `cutefish/clipboard-history` data. No automatic startup sweep or
  broad deletion of unindexed files. A D-Bus name alone is not storage
  authority.
- Existing [restricted data-control](https://github.com/os-medusa/lawn-compositor/blob/384f24991a75d17f6428cd6e7796ddfe544499a7/src/wayland/restricted_globals.rs#L72-L77)
  exposes ext-data-control v1 and wlr-data-control v2 according to the current
  compositor's policy. The [executable policy](https://github.com/os-medusa/lawn-compositor/blob/384f24991a75d17f6428cd6e7796ddfe544499a7/src/core/session_security.rs#L18-L33)
  includes the installed legacy service and explicit clipboard-client
  options, but the [canonical session launcher](https://github.com/os-medusa/lawn-compositor/blob/384f24991a75d17f6428cd6e7796ddfe544499a7/src/bin/lawn-session.rs#L1152-L1164)
  intentionally rejects arbitrary user-supplied privileged options. Dock and
  Panel supervised roles are not clipboard grants. The actual installed
  Shell must receive verified, scoped authorization under the supported
  policy, not by assuming identity from a process name, application ID or
  D-Bus name. Native access/delivery remains [#19](https://github.com/os-medusa/lawn-compositor/issues/19);
  scoped connection authority remains [#21](https://github.com/os-medusa/lawn-compositor/issues/21).
- The [Lawn Toolkit clipboard adapter audited at 85f7dcd1](https://github.com/os-medusa/lawn-toolkit/blob/85f7dcd1fc710a57471da3f6140fc446ff237be4/src/ui/clipboard.rs#L127-L166),
  unchanged in the current Toolkit pin, reconstructs MIME data from an
  already-read GPUI ClipboardItem. The actual
  [GPUI-fast 0.1.24 Wayland client](https://github.com/longbridge/gpui-fast/blob/b1e7ad51e41173c6a7919c71bf0c7179395629e1/crates/gpui_platform_linux/src/linux/wayland/client.rs#L243-L299)
  binds ordinary data-device and primary selection, and [its private reader](https://github.com/longbridge/gpui-fast/blob/b1e7ad51e41173c6a7919c71bf0c7179395629e1/crates/gpui_platform_linux/src/linux/wayland/clipboard.rs#L196-L211)
  fetches text or image before returning a ClipboardItem. The pinned public
  adapter does not expose a data-control client or the full prefetch MIME
  offer/opaque current generation. Do not poll that editor clipboard API as
  history transport. A supported client adapter must use the existing
  authorized data-control protocol on the shared connection, not an extra
  Wayland connection or an unsafe raw-display workaround.
- Accept only the current authenticated unlocked session, seat and selection
  offer/generation. Inspect its complete offered MIME list before choosing
  data; password and either exact self-history marker are excluded. A marker
  does not authenticate its owner. Bound selected formats and payload,
  discard stale transfers, and require current exact picker entry and target
  for delivery. Copy/paste semantics are mediated by existing compositor
  policy; no synthetic input bypass.
- Present current selected/visible image previews only from bounded, verified
  stored pixels. Retain exact old view/assets until real frame/surface
  teardown is established, bound current plus retired ownership slots and
  stop admitting when the release backlog is full. Clearing an in-memory
  ImageView is not evidence of native scene/atlas retirement or GPU
  zeroization. The compositor's secure shield remains independent on lock,
  seat/session loss. Frame/input/resource lifecycle stays [#16](https://github.com/os-medusa/lawn-compositor/issues/16).

Startup remains disabled until the actual supported session, writer ownership,
configured native surfaces, input and storage/selection delivery have been
qualified. Local model, storage and GUI fixtures do not establish those facts.
