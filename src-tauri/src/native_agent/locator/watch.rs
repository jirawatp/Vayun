//! Strict typed and local-planner forms share a single bounded request.
use super::{parse_fields, Request};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::native_agent) struct WatchLimits {
    pub(in crate::native_agent) seconds: u32,
    pub(in crate::native_agent) clicks: u32,
    pub(in crate::native_agent) region: Option<[i32; 4]>,
}

pub(in crate::native_agent) fn parse_watch(goal: &str) -> Option<Request> {
    if goal.len() > 4096 || goal.chars().any(char::is_control) {
        return None;
    }
    watch_fields(&crate::mcp_native::parse_json(
        goal.strip_prefix("/watch_and_click ")?.as_bytes(),
    )?)
}

pub(in crate::native_agent) fn watch_fields(value: &Value) -> Option<Request> {
    let fields = value.as_object()?;
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "app" | "target" | "max_seconds" | "max_clicks" | "region"))
    {
        return None;
    }
    let app = value["app"].as_str()?;
    let target = value["target"].as_str()?;
    let mut request = parse_fields(&format!("{app} | {target}"), true)?;
    if request.app != app || request.description != target || target.chars().count() > 80 {
        return None;
    }
    let bound = |key: &str, default: u32, cap: u32| {
        let n = match fields.get(key) {
            None => return Some(default),
            Some(number) => number.as_u64()?,
        };
        (n > 0).then_some(n.min(u64::from(cap)) as u32)
    };
    let region = match fields.get("region") {
        None => None,
        Some(raw) => {
            let [l, t, r, b] = serde_json::from_value::<[i32; 4]>(raw.clone()).ok()?;
            if l < 0 || t < 0 || r.checked_sub(l)? < 112 || b.checked_sub(t)? < 112 {
                return None;
            }
            Some([l, t, r, b])
        }
    };
    request.click = false;
    request.watch = Some(WatchLimits {
        seconds: bound("max_seconds", 30, 120)?,
        clicks: bound("max_clicks", 600, 1000)?,
        region,
    });
    Some(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_never_inherits_a_single_click_or_search_and_rejects_ambiguous_scope() {
        let parse = |body: &str| parse_watch(&format!("/watch_and_click {body}"));
        let normal = parse(r#"{"app":"Notes","target":"Save"}"#).unwrap();
        assert!(!normal.click());
        assert_eq!(
            normal.watch.unwrap(),
            WatchLimits {
                seconds: 30,
                clicks: 600,
                region: None
            }
        );
        let bounded =
            parse(r#"{"app":"Notes","target":"Save","max_seconds":300,"max_clicks":6000,"region":[0,12,112,124]}"#)
                .unwrap();
        assert_eq!(
            bounded.watch.unwrap(),
            WatchLimits {
                seconds: 120,
                clicks: 1000,
                region: Some([0, 12, 112, 124])
            }
        );
        for extra in [
            r#""app":"Other""#,
            r#""max_clicks":0"#,
            r#""max_seconds":-2"#,
            r#""max_clicks":1.9"#,
            r#""region":[1,0,112,112]"#,
            r#""region":null"#,
            r#""auto":true"#,
        ] {
            assert!(parse(&format!(r#"{{"app":"Notes","target":"Save",{extra}}}"#)).is_none());
        }
        assert!(parse(r#"{"app":"Vayun","target":"Allow"}"#).is_none());
        assert!(super::super::reserved(" /WATCH_AND_CLICK bad"));
    }
}
