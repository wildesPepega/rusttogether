//! Seasonal events (snow, Easter eggs, ...). The browser knows the dates and draws them
//! (`web/js/events.js`); the server only stores which ones the admin allows.

use std::collections::BTreeMap;

/// Id and whether it is on until the admin decides.
pub const EVENTS: [(&str, bool); 7] = [
    ("advent", true),
    ("snow", true),
    ("newyear", true),
    ("valentine", true),
    // a joke is not for everybody
    ("april", false),
    ("easter", true),
    ("halloween", true),
];

pub fn exists(id: &str) -> bool {
    EVENTS.iter().any(|(e, _)| *e == id)
}

/// Every event with its state; `chosen` holds what the admin changed.
pub fn states(chosen: &BTreeMap<String, bool>) -> BTreeMap<&'static str, bool> {
    EVENTS.iter().map(|(id, on)| (*id, chosen.get(*id).copied().unwrap_or(*on))).collect()
}

/// The ids that are on, comma-separated, for the page.
pub fn enabled(chosen: &BTreeMap<String, bool>) -> String {
    states(chosen).into_iter().filter(|(_, on)| *on).map(|(id, _)| id).collect::<Vec<_>>().join(",")
}
