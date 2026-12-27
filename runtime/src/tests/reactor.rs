use crate::reactor::Reactor;

#[test]
fn only_one_at_a_time() {
    let reactor = Reactor::new().unwrap();
    let turn = reactor.try_hold();
    assert!(turn.is_some());
    assert!(reactor.try_hold().is_none());
    assert!(reactor.try_hold().is_none(), "asking has opened it");
    drop(turn);
    assert!(reactor.try_hold().is_some());
}
