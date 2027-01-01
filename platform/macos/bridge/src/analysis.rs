use idmix_core::analysis::{Analyzer, Levels, Settings};
use std::slice;

#[unsafe(no_mangle)]
extern "C" fn idmix_analyzer_new(sample_rate: f64) -> *mut Analyzer {
    Box::into_raw(Box::new(Analyzer::new(sample_rate)))
}

// The C caller owns this handle and must not use it concurrently.
#[unsafe(no_mangle)]
unsafe extern "C" fn idmix_analyzer_free(analyzer: *mut Analyzer) {
    if !analyzer.is_null() {
        drop(unsafe { Box::from_raw(analyzer) });
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn idmix_analyzer_set(analyzer: *mut Analyzer, settings: *const Settings) {
    if let (Some(analyzer), Some(settings)) = unsafe { (analyzer.as_mut(), settings.as_ref()) } {
        analyzer.set(*settings);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn idmix_analyzer_process(
    analyzer: *mut Analyzer, left: *const f32, right: *const f32, frames: usize,
) {
    if left.is_null() || right.is_null() || frames == 0 || frames > isize::MAX as usize / size_of::<f32>() {
        return;
    }
    if let Some(analyzer) = unsafe { analyzer.as_mut() } {
        analyzer.process(unsafe { slice::from_raw_parts(left, frames) }, unsafe { slice::from_raw_parts(right, frames) });
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn idmix_analyzer_read(analyzer: *const Analyzer, out: *mut Levels) {
    if !out.is_null() && let Some(analyzer) = unsafe { analyzer.as_ref() } {
        unsafe { out.write(analyzer.levels()) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn idmix_analyzer_reset(analyzer: *mut Analyzer) {
    if let Some(analyzer) = unsafe { analyzer.as_mut() } {
        analyzer.reset();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn idmix_analyzer_reset_loudness(analyzer: *mut Analyzer) {
    if let Some(analyzer) = unsafe { analyzer.as_mut() } {
        analyzer.reset_loudness();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn idmix_analyzer_column(
    analyzer: *mut Analyzer, channel: u32, fft_size: usize, reassign: bool,
    f_min: f64, f_max: f64, out_db: *mut f32, rows: usize,
) {
    if out_db.is_null() || rows == 0 || rows > isize::MAX as usize / size_of::<f32>() {
        return;
    }
    if let Some(analyzer) = unsafe { analyzer.as_mut() } {
        analyzer.column(channel, fft_size, reassign, f_min, f_max, unsafe { slice::from_raw_parts_mut(out_db, rows) });
    }
}
