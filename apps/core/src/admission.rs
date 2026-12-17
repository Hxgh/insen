pub const RC001: &str = "RC001";
pub const RC003: &str = "RC003";

const ACCEPTED_NAMES: &[&str] = &[
    "mi rc",
    "xiaomi bluetooth remote 2",
    "xiaomi bluetooth remote 2 pro",
    "小米蓝牙语音遥控器",
    "小米蓝牙遥控器2",
    "小米蓝牙遥控器2 pro",
    "小米蓝牙遥控器 2",
    "小米蓝牙遥控器 2 pro",
];
const REJECTED_NAMES: &[&str] = &[
    "chromecast",
    "chromecast remote",
    "chromecast 遥控器",
    "remote g10",
    "remoteg10",
    "g10",
    "arn9",
];

fn normalize(name: &str) -> String {
    name.trim()
        .to_lowercase()
        .replace(['_', '-'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn known_name(name: &str) -> bool {
    ACCEPTED_NAMES.contains(&normalize(name).as_str())
}

/// ATVV is shared by unrelated products. Only reconnect a renamed device if its
/// CoreBluetooth identifier was previously confirmed by a successful handshake.
pub(crate) fn accepts(
    preferred: Option<&str>,
    skipped: Option<&str>,
    id: &str,
    advertised: Option<&str>,
    system: Option<&str>,
) -> bool {
    if skipped == Some(id)
        || [advertised, system]
            .into_iter()
            .flatten()
            .any(|name| REJECTED_NAMES.contains(&normalize(name).as_str()))
    {
        return false;
    }
    match preferred {
        Some(saved) => saved.eq_ignore_ascii_case(id),
        None => advertised.is_some_and(known_name) || system.is_some_and(known_name),
    }
}

pub fn model_from_number(model: &str) -> Option<&'static str> {
    let model = model.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    [RC001, RC003]
        .into_iter()
        .find(|code| code.eq_ignore_ascii_case(model))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_known_name() {
        assert!(accepts(None, None, "a", Some(" MI RC "), None));
        assert!(accepts(None, None, "a", None, Some("小米蓝牙遥控器 2 Pro")));
        assert!(accepts(Some("a"), None, "a", None, Some("Renamed")));
        assert!(!accepts(Some("a"), None, "b", Some("MI RC"), None));
        assert!(!accepts(None, Some("a"), "a", Some("MI RC"), None));
    }
    #[test]
    fn rejects_foreign_product_before_atvv() {
        for name in ["Remote-G10", "Chromecast", "ARN9"] {
            assert!(!accepts(Some("a"), None, "a", Some(name), Some("MI RC")));
        }
    }
    #[test]
    fn rejects_unnamed_atvv() {
        assert!(!accepts(None, None, "a", None, None));
    }
    #[test]
    fn model_is_authoritative() {
        assert_eq!(model_from_number("rc003\0"), Some(RC003));
        assert_eq!(model_from_number(" RC001 "), Some(RC001));
        assert_eq!(model_from_number("RC0030"), None);
        assert_eq!(model_from_number("ARN9"), None);
    }
}
