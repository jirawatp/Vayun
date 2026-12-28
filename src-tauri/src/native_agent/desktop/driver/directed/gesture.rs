//! Freeze the window-pixel gesture at begin. Protocol 6 binds the primitive
//! to that operation. Execute carries neither fresh coordinates nor a second
//! intent. Only a click may negotiate or receive an integrated click contract.
use super::{
    acknowledged, acknowledged_write, begin, confirmed, dispatched, empty, json, pointer_context, ready_pointer,
    supported, surface_offer, token, Image, Input, Result, Value, DENIED, MAX_DIMENSION,
};

#[derive(Clone, Copy)]
pub(super) enum Gesture<'a> {
    Click {
        at: [i32; 2],
        button: &'a str,
        count: u8,
    },
    Scroll {
        at: [i32; 2],
        direction: &'a str,
        pages: f64,
    },
    Drag {
        from: [i32; 2],
        to: [i32; 2],
    },
}

impl<'a> Gesture<'a> {
    fn valid(self) -> bool {
        match self {
            Self::Click { button, count, .. } => supported(button, count),
            Self::Scroll { direction, pages, .. } => {
                matches!(direction, "up" | "down" | "left" | "right") && pages > 0.0 && pages <= 10.0
            }
            Self::Drag { from, to } => from != to,
        }
    }

    pub(super) fn checked(input: Input<'a>, image: &Image) -> Result<Self> {
        let gesture = match input {
            Input::Click { x, y, button, count } => Self::Click {
                at: [x, y],
                button,
                count,
            },
            Input::Scroll { at, direction, pages } => Self::Scroll { at, direction, pages },
            Input::Drag { from, to } => Self::Drag { from, to },
            _ => return Err(DENIED),
        };
        if !gesture.valid() {
            return Err(DENIED);
        }
        // Validate the actual approved image, but keep application pixels
        // on the wire. Never feed desktop coordinates to this operation.
        match gesture {
            Self::Click { at, .. } | Self::Scroll { at, .. } => {
                image.physical(at, true)?;
            }
            Self::Drag { from, to } => {
                if image.physical(from, true)? == image.physical(to, true)? {
                    return Err(DENIED);
                }
            }
        }
        Ok(gesture)
    }

    // The driver allowlist compares the entire re-encoded request. Reject
    // extra keys, held gestures, global coordinates and alternate intents.
    pub(super) fn decode(params: &'a Value) -> Option<Self> {
        let intent = &params["intent"];
        let p = &intent["parameters"];
        let pixel = |key: &str| {
            p[key]
                .as_u64()
                .filter(|n| *n < u64::from(MAX_DIMENSION))
                .map(|n| n as i32)
        };
        let gesture = match intent["kind"].as_str()? {
            "click" => Self::Click {
                at: [pixel("x")?, pixel("y")?],
                button: p["button"].as_str()?,
                count: p["count"].as_u64()?.try_into().ok()?,
            },
            "scroll" => Self::Scroll {
                at: [pixel("x")?, pixel("y")?],
                direction: p["direction"].as_str()?,
                pages: p["pages"].as_f64()?,
            },
            "drag" => Self::Drag {
                from: [pixel("fromX")?, pixel("fromY")?],
                to: [pixel("toX")?, pixel("toY")?],
            },
            _ => return None,
        };
        gesture.valid().then_some(gesture)
    }

    pub(super) fn begin(self, target: &Value, version: &str) -> Value {
        let intent = match self {
            Self::Click { at, button, count } => return begin(target, version, at, button, count),
            Self::Scroll {
                at: [x, y],
                direction,
                pages,
            } => {
                json!({"kind":"scroll","parameters":{"x":x,"y":y,"direction":direction,"pages":pages}})
            }
            Self::Drag {
                from: [x, y],
                to: [tx, ty],
            } => {
                json!({"kind":"drag","parameters":{"fromX":x,"fromY":y,"toX":tx,"toY":ty}})
            }
        };
        json!({"mode":"write","target":target,"dispatchEvidence":"v1","intent":intent})
    }

    pub(super) fn operation<'b>(self, opened: &'b Value, target: &Value, version: &str) -> Result<&'b str> {
        match self {
            Self::Click { .. } => acknowledged(opened, target, version),
            _ if opened.get("clickContract").is_some() => Err(DENIED),
            _ => acknowledged_write(opened, target),
        }
    }

    pub(super) fn select<'b>(self, facts: &'b Value, target: &Value) -> Result<Offer<'b>> {
        if matches!(self, Self::Click { .. }) {
            let (id, family) = surface_offer(facts, target)?;
            return Ok(Offer::Click { id, family });
        }
        // No object-based native_scroll, element resolver, preparation or
        // app_drag (held press). Only one unambiguous raw pointer offer.
        let [p] = pointer_context(facts, target)? else {
            return Err(DENIED);
        };
        if !ready_pointer(p)
            || p.get("click").is_some()
            || p["backgroundPreparation"] != "no"
            || p.get("preparationOptions").is_some_and(|v| !empty(v))
        {
            return Err(DENIED);
        }
        Ok(Offer::Raw(
            token(&p["id"]).map_err(|_| DENIED)?,
            matches!(self, Self::Drag { .. }),
        ))
    }
}

pub(super) enum Offer<'a> {
    Click { id: &'a str, family: &'a str },
    Raw(&'a str, bool),
}

impl Offer<'_> {
    pub(super) fn id(&self) -> &str {
        match self {
            Self::Click { id, .. } | Self::Raw(id, _) => id,
        }
    }

    pub(super) fn confirmed(self, reply: &Value, target: &Value) -> bool {
        match self {
            Self::Click { family, .. } => confirmed(reply, target, family),
            Self::Raw(_, drag) => reply.get("click").is_none() && dispatched(reply, target, drag),
        }
    }
}
