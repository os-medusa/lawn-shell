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

The existing Lawn Toolkit is used as a separately licensed dependency pinned
to revision `85f7dcd1fc710a57471da3f6140fc446ff237be4`. Shell does not
depend on or compile the compositor source tree.

The source `src/shell/notification/centre_card_content.rs` additionally carries
the historical notice:

> Copyright 2026 Reion Wong <reionwong@gmail.com>
>
> SPDX-License-Identifier: BSD-3-Clause

The Cutefish BSD license applies to its original contributions; the combined
Shell work retains the GPL-3.0-only license.
