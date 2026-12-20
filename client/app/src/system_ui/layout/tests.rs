use super::*;

#[test]
fn rect_contains_edges() {
    let r = Rect::new(10.0, 20.0, 30.0, 40.0);
    assert!(r.contains(10.0, 20.0));
    assert!(r.contains(39.9, 59.9));
    assert!(!r.contains(40.0, 20.0));
    assert!(!r.contains(10.0, 60.0));
}

#[test]
fn hit_test_prefers_later_registration_order_via_rev() {
    let mut tree = LayoutTree::default();
    tree.register_hit(WidgetId::TabExit, Rect::new(0.0, 0.0, 100.0, 100.0));
    tree.register_hit(WidgetId::ExitClientOnly, Rect::new(10.0, 10.0, 20.0, 20.0));
    assert_eq!(tree.hit_test(15.0, 15.0), Some(WidgetId::ExitClientOnly));
    assert_eq!(tree.hit_test(50.0, 50.0), Some(WidgetId::TabExit));
    assert_eq!(tree.hit_test(200.0, 200.0), None);
}
