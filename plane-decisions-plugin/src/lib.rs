// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The `decisions` plane as a droppable busbar plugin: the `cdylib` a signed tarball carries
//! (`kind: plane`, key `decision`, dialects `jev` and `nanojev`).

#![forbid(unsafe_code)]

busbar_contract::export_door!(busbar_plane_decisions::door);
