//! End-to-end fake-audio pipeline integration test (see #4 and #28).

use squawk_core::asr::{AsrEngine, CancelToken, DecodeOpts, LoadOpts, ModelHandle};
use squawk_core::audio::{ASR_SAMPLE_RATE, AudioRing, AudioSource, Resampler};
use squawk_core::text::{PipelineConfig, ProcessContext, process};
use squawk_core::vad::{EnergyVad, Hysteresis, Segmenter, VAD_FRAME_SAMPLES, Vad, VadConfig};
use squawk_platform::insert::{InsertOptions, TextInserter};
use squawk_testkit::{RecordingInserter, ScriptedAsr, ToneSource};

#[test]
fn wav_to_text_pipeline_with_fakes() {
    let mut source = ToneSource::new(3.0, 180.0);
    let mut ring = AudioRing::new(ASR_SAMPLE_RATE as usize);
    let mut resampler = Resampler::new(source.sample_rate(), ASR_SAMPLE_RATE, 1600).unwrap();
    let mut vad = EnergyVad::new(0.05);
    let mut hysteresis = Hysteresis::new(VadConfig::default()).unwrap();
    let mut segmenter = Segmenter::new(VadConfig::default()).unwrap();
    let mut asr = ScriptedAsr::new("hello local dictation twenty three period");
    asr.load(
        &ModelHandle {
            id: "fake".into(),
            path: "fake".into(),
            family: "fake".into(),
            language: None,
        },
        &LoadOpts::default(),
    )
    .unwrap();
    let mut inserter = RecordingInserter::new();

    let mut buf = vec![0.0_f32; 1600];
    let mut committed = String::new();
    loop {
        let n = source.read(&mut buf);
        if n == 0 {
            break;
        }
        let resampled = resampler.process(&buf[..n]).unwrap();
        ring.push(&resampled);
        let popped = ring.pop(&mut buf);
        for frame in buf[..popped].as_chunks::<VAD_FRAME_SAMPLES>().0 {
            let p = vad.probability(frame).unwrap();
            // Track boundaries with hysteresis; segmenter also produces bounded segments.
            hysteresis.step(p);
            if let Some(_segment) = segmenter.push_probability(p) {
                let transcript = asr
                    .transcribe(frame, &DecodeOpts::default(), &CancelToken::new())
                    .unwrap();
                let out = process(
                    &transcript.text,
                    &PipelineConfig::default(),
                    &ProcessContext::default(),
                );
                committed.push_str(&out.text);
            }
        }
    }
    if let Some(_segment) = segmenter.finish() {
        let transcript = asr
            .transcribe(
                &[0.1; VAD_FRAME_SAMPLES],
                &DecodeOpts::default(),
                &CancelToken::new(),
            )
            .unwrap();
        let out = process(
            &transcript.text,
            &PipelineConfig::default(),
            &ProcessContext::default(),
        );
        committed.push_str(&out.text);
    }
    inserter
        .insert(&committed, &InsertOptions::default())
        .unwrap();
    assert!(inserter.text().contains("Hello local dictation 23."));
    assert!(hysteresis.force_end().is_some());
}
