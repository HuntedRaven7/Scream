//! Property invariants for the hotkey state machine (#18, #29).

use proptest::prelude::*;
use squawk_platform::hotkeys::{HotkeyCommand, HotkeyEvent, HotkeyMode, HotkeyStateMachine};

fn event_strategy() -> impl Strategy<Value = HotkeyEvent> {
    prop_oneof![
        Just(HotkeyEvent::Press),
        Just(HotkeyEvent::Release),
        Just(HotkeyEvent::Toggle),
        Just(HotkeyEvent::Cancel),
        Just(HotkeyEvent::Timeout),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn cancel_never_leaves_recording_stuck(events in prop::collection::vec(event_strategy(), 1..50)) {
        for mode in [HotkeyMode::Hold, HotkeyMode::Toggle, HotkeyMode::HandsFree] {
            let mut sm = HotkeyStateMachine::new(mode);
            for event in events.iter().copied() {
                sm.step(event);
            }
            prop_assert_eq!(sm.step(HotkeyEvent::Cancel), HotkeyCommand::Cancel);
            prop_assert!(!sm.is_active());
            prop_assert!(!sm.is_pressed());
        }
    }

    #[test]
    fn timeout_releases_held_key(events in prop::collection::vec(event_strategy(), 1..50)) {
        let mut sm = HotkeyStateMachine::new(HotkeyMode::Hold);
        for event in events.iter().copied() {
            sm.step(event);
        }
        sm.step(HotkeyEvent::Timeout);
        prop_assert!(!sm.is_pressed());
    }
}
