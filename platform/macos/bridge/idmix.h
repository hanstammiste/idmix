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

#endif
