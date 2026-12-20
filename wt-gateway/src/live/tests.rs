use super::*;
use alchemy_protocol::wt_control::WT_PROTOCOL_PIN;
use std::collections::HashMap;

#[test]
fn chrome_quoted_wt_available_protocols_strips_quotes() {
    let mut h = HashMap::new();
    h.insert("wt-available-protocols".into(), "\"alchemy-wt/1\"".into());
    let offered = offered_protocols_from_headers(&h);
    assert_eq!(offered, vec![WT_PROTOCOL_PIN]);
}
