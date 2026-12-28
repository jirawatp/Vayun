// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/NativeWindowPoint.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The `inputContext` reply for one point of a bound window: which single
//! gesture may follow, on exactly the window the client named.
use super::binding::Binding;
use serde_json::{json, Value};

/// `observed` and `primitive` are fresh tokens. The later `execute` must
/// name the same primitive. Call this only after the window was validated,
/// the point was resolved and nothing blocks it: the reply claims all three.
/// The client accepts exactly this shape and no other.
#[allow(dead_code, reason = "used by the directed part")]
pub(crate) fn input_context(binding: &Binding, observed: &str, primitive: &str, click: bool) -> Value {
    let mut offer = json!({"id": primitive, "unit": "pointer_sequence", "channel": "pointer", "globalInput": "no",
        "supported": "yes", "readiness": "yes", "pending": [], "backgroundPreparation": "no"});
    if click {
        offer["click"] = json!({"delivery": "surface_pointer", "interaction": "pointer", "admission": "ready",
            "reason": null, "preparationOptions": [], "preferenceProfile": "default",
            "routeFamily": "windows.windowMessage"});
    } else {
        offer["preparationOptions"] = json!([]);
    }
    json!({"kind": "inputContext", "binding": binding.value(), "observed": observed,
        "targetLabel": "Original window point", "identity": "yes", "withinScope": "yes", "enabled": "unknown",
        "blockedBy": [], "within": [], "primitives": [offer],
        "input": {"foregroundSurface": null, "keyboardSurface": null, "focusedNode": null, "focusAncestors": [],
            "editor": null, "editorOwner": null, "selectionKnown": "unknown", "geometryCurrent": "yes",
            "windowRoute": "yes", "pointerRoute": "yes"}})
}
