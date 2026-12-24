//! Criterion micro-benchmarks for hot-path core operations (#33).

use criterion::{Criterion, criterion_group, criterion_main};
use squawk_core::audio::{AudioRing, Resampler};
use squawk_core::journal::{JournalRecord, JournalWriter};
use squawk_core::text::{PipelineConfig, ProcessContext, process};

fn bench_resampler(c: &mut Criterion) {
    let mut r = Resampler::new(48_000, 16_000, 1600).unwrap();
    let input = vec![0.2_f32; 1600];
    c.bench_function("resample_48k_to_16k_1600_frames", |b| {
        b.iter(|| r.process(&input).unwrap());
    });
}

fn bench_audio_ring(c: &mut Criterion) {
    let mut ring = AudioRing::new(16_000);
    let chunk = [0.1_f32; 1600];
    c.bench_function("spsc_ring_push_pop_1600", |b| {
        b.iter(|| {
            ring.push(&chunk);
            let mut out = [0.0_f32; 1600];
            ring.pop(&mut out);
        });
    });
}

fn bench_text_pipeline(c: &mut Criterion) {
    let cfg = PipelineConfig::default();
    let ctx = ProcessContext::default();
    c.bench_function("text_pipeline_sentence", |b| {
        b.iter(|| process("um hello world twenty three period", &cfg, &ctx));
    });
}

fn bench_journal_append(c: &mut Criterion) {
    let dir = tempfile::tempdir().unwrap();
    let mut writer = JournalWriter::open(dir.path()).unwrap();
    let record = JournalRecord::SegmentCommitted {
        index: 0,
        text: "hello world".into(),
    };
    c.bench_function("journal_append_record", |b| {
        b.iter(|| writer.append(&record).unwrap());
    });
}

criterion_group!(
    benches,
    bench_resampler,
    bench_audio_ring,
    bench_text_pipeline,
    bench_journal_append
);
criterion_main!(benches);
