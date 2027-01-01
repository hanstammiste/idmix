#ifndef IDMIX_NATIVE_H
#define IDMIX_NATIVE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// The bytes are borrowed until the callback returns. The callback runs off the main thread.
typedef void (*idmix_event_fn)(const uint8_t *bytes, size_t length);
bool idmix_start(bool demo, idmix_event_fn event);
bool idmix_send(const uint8_t *bytes, size_t length);
void idmix_stop(void);

// Pure graph helpers. Each fills 161 samples spaced logarithmically from 20 Hz to 20 kHz.
void idmix_eq_response(uint8_t kind, double frequency, double gain_db, double q, double output[161]);
void idmix_phase_response(bool enabled, bool second_order, double degrees, bool polarity, double output[161]);

// Analysis handles are thread-confined. Buffers are borrowed only during each call.
#define IDMIX_BANDS 36
typedef struct {
    float rms_seconds, correlation_seconds, release_db_per_second, hold_seconds;
    bool rms_plus3;
} IdmixAnalyzerSettings;
typedef struct {
    float peak[2], peak_hold[2], rms[2], correlation, bands[IDMIX_BANDS], band_peaks[IDMIX_BANDS];
    float lufs_momentary, lufs_short_term, lufs_integrated;
    float true_peak[2];
} IdmixLevels;
typedef struct IdmixAnalyzer IdmixAnalyzer;
IdmixAnalyzer *idmix_analyzer_new(double sample_rate);
void idmix_analyzer_free(IdmixAnalyzer *analyzer);
void idmix_analyzer_set(IdmixAnalyzer *analyzer, const IdmixAnalyzerSettings *settings);
void idmix_analyzer_process(IdmixAnalyzer *analyzer, const float *left, const float *right, size_t frames);
void idmix_analyzer_read(const IdmixAnalyzer *analyzer, IdmixLevels *out);
void idmix_analyzer_reset(IdmixAnalyzer *analyzer);
void idmix_analyzer_reset_loudness(IdmixAnalyzer *analyzer);
void idmix_analyzer_column(IdmixAnalyzer *analyzer, uint32_t channel, size_t fft_size, bool reassign,
                           double f_min, double f_max, float *out_db, size_t rows);

#endif
