//! The emotes past the original's (`super::super::custom_emotes`).

use super::*;

#[test]
fn who_never_asked_sees_the_dance() {
    let mut f = Fixture::new();
    let (alice, bob, carol) = (f.account("Alice"), f.account("Bob"), f.account("Carol"));
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    let (mut to_carol, _) = f.join(3, carol, 43);
    f.host.custom_emotes_asked(SessionId(2));
    for reader in [&mut to_alice, &mut to_bob, &mut to_carol] {
        drain(reader);
    }
    f.host.custom_emote(SessionId(1), 1003);
    assert_eq!(drain(&mut to_bob), [protocol::start_emote(41, 1003)]);
    assert_eq!(drain(&mut to_carol), [protocol::start_emote(41, 5)]);
    assert_eq!(drain(&mut to_alice), [], "its own client plays it already");
}
