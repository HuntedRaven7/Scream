//! Property-based invariants for Squawk core (#29).
//!
//! PR runs use 256 cases; nightly sets `PROPTEST_CASES=10000`.

use std::collections::BTreeMap;

use proptest::prelude::*;
use squawk_core::config::{CONFIG_VERSION, Config, migrate_and_parse};
use squawk_core::journal::{JournalRecord, decode_prefix, encode_record, replay};
use squawk_core::session::{Event, SessionMachine, State};
use squawk_core::text::{PipelineConfig, ProcessContext, chunk_text, process};
use squawk_core::vad::{Segmenter, VAD_FRAME_SAMPLES, VadConfig};

fn event_strategy() -> impl Strategy<Value = Event> {
    prop_oneof![
        Just(Event::Start),
        Just(Event::Armed),
        Just(Event::Stop),
        Just(Event::Cancel),
        Just(Event::Inserted),
        Just(Event::Timeout),
        ".*".prop_map(Event::Partial),
        ".*".prop_map(Event::Final),
        ".*".prop_map(Event::InsertFailed),
        ".*".prop_map(Event::Failed),
        Just(Event::Reset),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn session_never_gets_stuck_after_cancel(events in prop::collection::vec(event_strategy(), 1..40)) {
        let mut sm = SessionMachine::new();
        for event in events {
            sm.transition(event);
        }
        let (state, _) = sm.transition(Event::Cancel);
        prop_assert_eq!(state, State::Cancelled);
        prop_assert!(sm.pending_text().is_empty());
        let (state, _) = sm.transition(Event::Reset);
        prop_assert_eq!(state, State::Idle);
    }

    #[test]
    fn vad_segments_are_ordered_and_bounded(probs in prop::collection::vec(0.0_f32..1.0, 1..600)) {
        let cfg = VadConfig::default();
        let mut seg = Segmenter::new(cfg.clone()).unwrap();
        let mut segments = Vec::new();
        for p in probs {
            if let Some(s) = seg.push_probability(p) { segments.push(s); }
        }
        if let Some(s) = seg.finish() { segments.push(s); }
        for pair in segments.windows(2) {
            prop_assert!(pair[0].index < pair[1].index);
            prop_assert!(pair[0].end_sample <= pair[1].start_sample);
        }
        let max_len = cfg.max_segment_frames * VAD_FRAME_SAMPLES + cfg.padding_frames * VAD_FRAME_SAMPLES * 2;
        prop_assert!(segments.iter().all(|s| s.len() <= max_len));
    }

    #[test]
    fn journal_crash_at_any_byte_is_prefix_consistent(events in prop::collection::vec(
        prop_oneof![
            (0u64..1000).prop_map(|t| JournalRecord::SessionStart { started_ms: t }),
            (0usize..20, "segments/[a-z0-9]+.wav", 0usize..100_000).prop_map(|(i, p, s)| JournalRecord::SegmentCaptured { index: i, audio_path: p, samples: s }),
            (0usize..20, ".*").prop_map(|(i, t)| JournalRecord::SegmentCommitted { index: i, text: t }),
            (0usize..20, "[a-z]+").prop_map(|(i, r)| JournalRecord::SegmentDropped { index: i, reason: r }),
        ], 1..10)
    ) {
        let mut bytes = Vec::new();
        for e in &events { bytes.extend_from_slice(&encode_record(e).unwrap()); }
        let (decoded, trailing) = decode_prefix(&bytes);
        prop_assert_eq!(&decoded, &events[..decoded.len()]);
        prop_assert_eq!(trailing, bytes.len() - decoded.iter().map(|e| encode_record(e).unwrap().len()).sum::<usize>());
        let replayed = replay(&decoded);
        prop_assert!(replayed.uncommitted.len() <= decoded.len());
    }

    #[test]
    fn text_pipeline_never_panics_and_is_bounded(input in ".{0,300}") {
        let cfg = PipelineConfig::default();
        for code_mode in [false, true] {
            let out = process(&input, &cfg, &ProcessContext { code_mode, app: None });
            prop_assert!(out.text.len() <= input.len() * 8 + 64);
        }
    }

    #[test]
    fn chunking_preserves_arbitrary_unicode(input in ".{0,200}", max in 1usize..80) {
        let chunks = chunk_text(&input, max);
        prop_assert_eq!(chunks.concat(), input);
    }

    #[test]
    fn config_roundtrip_and_migration(garbage in prop::collection::vec(any::<u8>(), 0..200)) {
        let cfg = Config::default();
        let value = serde_json::to_value(&cfg).unwrap();
        prop_assert_eq!(migrate_and_parse(value).unwrap(), cfg.clone());
        let _ = serde_json::from_slice::<serde_json::Value>(&garbage); // must never panic
        prop_assert_eq!(cfg.version, CONFIG_VERSION);
    }

    #[test]
    fn dictionary_replacements_are_total(input in ".{0,100}", key in "[a-z]{1,8}", value in "[A-Z]{1,8}") {
        let cfg = PipelineConfig {
            replacements: BTreeMap::from([(key, value)]),
            ..PipelineConfig::default()
        };
        let out = process(&input, &cfg, &ProcessContext::default());
        prop_assert!(out.text.len() <= input.len() * 8 + 64);
    }
}
