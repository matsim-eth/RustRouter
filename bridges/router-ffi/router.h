/* Declares JSON protocol 1 and owned binary coordinate-stream ABI 1. */
#ifndef MULTIMODAL_ROUTER_H
#define MULTIMODAL_ROUTER_H
#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
#ifdef __cplusplus
extern "C" {
#endif
int32_t mmr_protocol_version(void);
int32_t mmr_api_version(void);
/* input must be a live NUL-terminated UTF-8 buffer for the duration of the call. */
char *mmr_request(int64_t handle, const char *input);
/* Call exactly once for each non-null response from this same loaded library. */
void mmr_free(char *response);
/* Additive coordinate-stream ABI 1; JSON protocol 1 remains compatible. */
typedef struct {
    double origin_x, origin_y, destination_x, destination_y, departure;
} MmrCoordinateQuery;
typedef struct {
    uint32_t status, search_truncated, departure, arrival, boardings;
    uint32_t access_stop, access_duration, egress_stop, egress_duration;
    double generalized_cost;
    uint64_t leg_offset, leg_count, error_offset, error_length;
    uint64_t statistics[10];
} MmrCoordinateJourney;
typedef struct { uint32_t kind, from, to, trip, departure, arrival; } MmrCoordinateLeg;
typedef struct {
    const MmrCoordinateJourney *journeys;
    size_t journey_count;
    const MmrCoordinateLeg *legs;
    size_t leg_count;
    const uint8_t *errors;
    size_t error_bytes;
    const char *error;
} MmrCoordinateBatchView;
typedef struct MmrCoordinateStream MmrCoordinateStream;
typedef struct MmrCoordinateBatch MmrCoordinateBatch;
uint32_t mmr_coordinate_batch_version(void);
/* Copies numeric queries once, uses execution.threads, retains bounded ordered results.
   Departure is service-day seconds; output clocks/durations are milliseconds.
   The stream must have exclusive access during next/close. Check startup error. */
MmrCoordinateStream *mmr_coordinate_stream_open(int64_t handle, const MmrCoordinateQuery *queries,
                                              size_t count, size_t max_pending);
const char *mmr_coordinate_stream_error(const MmrCoordinateStream *stream);
MmrCoordinateBatch *mmr_coordinate_stream_next(MmrCoordinateStream *stream, size_t count);
/* View/arrays belong to the batch until free. Batch lifetime is independent of stream. */
bool mmr_coordinate_batch_view(const MmrCoordinateBatch *batch, MmrCoordinateBatchView *view);
void mmr_coordinate_batch_free(MmrCoordinateBatch *batch);
/* Cancels queued requests and waits for active searches; null pointers are permitted. */
void mmr_coordinate_stream_close(MmrCoordinateStream *stream);
#ifdef __cplusplus
}
#endif
#endif
