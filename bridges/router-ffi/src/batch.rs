//! Owns the binary coordinate-stream boundary; no query/result JSON crosses this ABI.
use mmrouter_service::coordinates::{Item, Query, Stream};
use std::{
    ffi::{CString, c_char},
    panic::{AssertUnwindSafe, catch_unwind},
};

/// Layout version 1: status 0=no path, 1=journey, 2=row error. All times are milliseconds.
#[repr(C)]
#[derive(Default)]
pub struct Journey {
    pub status: u32,
    pub search_truncated: u32,
    pub departure: u32,
    pub arrival: u32,
    pub boardings: u32,
    pub access_stop: u32,
    pub access_duration: u32,
    pub egress_stop: u32,
    pub egress_duration: u32,
    pub generalized_cost: f64,
    pub leg_offset: u64,
    pub leg_count: u64,
    pub error_offset: u64,
    pub error_length: u64,
    pub statistics: [u64; 10],
}
/// kind=0 is walking; kind=1 is transit. Trip is meaningful only for transit.
#[repr(C)]
pub struct Leg {
    pub kind: u32,
    pub from: u32,
    pub to: u32,
    pub trip: u32,
    pub departure: u32,
    pub arrival: u32,
}
/// Borrowed pointers remain valid until mmr_coordinate_batch_free; never free them individually.
#[repr(C)]
pub struct View {
    pub journeys: *const Journey,
    pub journey_count: usize,
    pub legs: *const Leg,
    pub leg_count: usize,
    pub errors: *const u8,
    pub error_bytes: usize,
    pub error: *const c_char,
}
pub struct Batch {
    journeys: Vec<Journey>,
    legs: Vec<Leg>,
    errors: Vec<u8>,
    error: Option<CString>,
}
impl Batch {
    fn error(message: impl ToString) -> Self {
        Self {
            journeys: Vec::new(),
            legs: Vec::new(),
            errors: Vec::new(),
            error: Some(
                CString::new(message.to_string().replace('\0', "\\0")).expect("sanitized error"),
            ),
        }
    }
    fn rows(rows: Vec<Item>) -> Self {
        let mut batch = Self {
            journeys: Vec::with_capacity(rows.len()),
            legs: Vec::new(),
            errors: Vec::new(),
            error: None,
        };
        for item in rows {
            let mut row = Journey::default();
            match item {
                Ok(None) => (),
                Err(error) => {
                    row.status = 2;
                    row.error_offset = batch.errors.len() as u64;
                    let message = format!("{error:#}");
                    row.error_length = message.len() as u64;
                    batch.errors.extend_from_slice(message.as_bytes());
                }
                Ok(Some(result)) => {
                    let j = result.journey;
                    let s = j.statistics;
                    row.status = 1;
                    row.search_truncated = u32::from(result.search_truncated);
                    row.departure = j.departure;
                    row.arrival = j.arrival;
                    row.boardings = j.boardings as u32;
                    row.generalized_cost = j
                        .generalized_cost
                        .expect("coordinate journeys have a weighted cost");
                    row.access_stop = result.access.stop;
                    row.access_duration = result.access.duration;
                    row.egress_stop = result.egress.stop;
                    row.egress_duration = result.egress.duration;
                    row.leg_offset = batch.legs.len() as u64;
                    row.leg_count = j.legs.len() as u64;
                    row.statistics = [
                        s.connections_scanned as u64,
                        s.connections_pruned as u64,
                        s.labels_improved as u64,
                        s.boarding_rounds as u64,
                        s.labels_pruned_by_history as u64,
                        s.labels_pruned_by_bound as u64,
                        s.transfers_considered as u64,
                        s.transfers_pruned as u64,
                        s.path_nodes as u64,
                        s.bound_settled_stops as u64,
                    ];
                    for leg in j.legs {
                        use multimodal_matsim_router::routing::Leg as Native;
                        batch.legs.push(match leg {
                            Native::Walk {
                                from,
                                to,
                                departure,
                                arrival,
                            } => Leg {
                                kind: 0,
                                from,
                                to,
                                trip: 0,
                                departure,
                                arrival,
                            },
                            Native::Transit {
                                from,
                                to,
                                trip,
                                departure,
                                arrival,
                            } => Leg {
                                kind: 1,
                                from,
                                to,
                                trip,
                                departure,
                                arrival,
                            },
                        });
                    }
                }
            }
            batch.journeys.push(row);
        }
        batch
    }
}
pub struct Session {
    stream: Option<Stream>,
    error: Option<CString>,
}

/// Binary coordinate ABI version, independent of the backwards-compatible JSON protocol.
#[unsafe(no_mangle)]
pub extern "C" fn mmr_coordinate_batch_version() -> u32 {
    1
}

/// Owns a copy of input before returning; workers use the existing native pool.
/// # Safety
/// `queries` must reference `count` aligned live Query values for this call. Null is allowed for count=0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmr_coordinate_stream_open(
    handle: i64,
    queries: *const Query,
    count: usize,
    max_pending: usize,
) -> *mut Session {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if count > isize::MAX as usize / size_of::<Query>() {
            return Err("query buffer is too large".to_owned());
        }
        if count > 0 && (queries.is_null() || !queries.is_aligned()) {
            return Err("null or unaligned query buffer".to_owned());
        }
        let rows = if count == 0 {
            Vec::new()
        } else {
            // SAFETY: Size/alignment checked; caller promises a live buffer.
            unsafe { std::slice::from_raw_parts(queries, count) }.to_vec()
        };
        Stream::open(handle, rows, max_pending).map_err(|e| format!("{e:#}"))
    }))
    .unwrap_or_else(|_| Err("native coordinate stream panicked".to_owned()));
    let session = match result {
        Ok(stream) => Session {
            stream: Some(stream),
            error: None,
        },
        Err(error) => Session {
            stream: None,
            error: Some(CString::new(error.replace('\0', "\\0")).expect("sanitized error")),
        },
    };
    Box::into_raw(Box::new(session))
}
/// Borrow a startup error; the returned string belongs to the session.
/// # Safety
/// `session` must be null or a live pointer returned by mmr_coordinate_stream_open.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmr_coordinate_stream_error(session: *const Session) -> *const c_char {
    if session.is_null() {
        return c"null stream".as_ptr();
    }
    // SAFETY: Caller promises a live session.
    unsafe { &*session }
        .error
        .as_ref()
        .map_or(std::ptr::null(), |e| e.as_ptr())
}
/// Return the next owned output batch; an empty batch means end of stream.
/// # Safety
/// `session` must be live and exclusively accessed for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmr_coordinate_stream_next(
    session: *mut Session,
    count: usize,
) -> *mut Batch {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if session.is_null() {
            return Batch::error("null stream");
        }
        // SAFETY: Caller promises exclusive access to a live session.
        let session = unsafe { &mut *session };
        if let Some(error) = &session.error {
            return Batch::error(error.to_string_lossy());
        }
        match session
            .stream
            .as_mut()
            .expect("valid session")
            .next_batch(count)
        {
            Ok(rows) => Batch::rows(rows),
            Err(error) => Batch::error(format!("{error:#}")),
        }
    }))
    .unwrap_or_else(|_| Batch::error("native coordinate batch panicked"));
    Box::into_raw(Box::new(result))
}
/// Copy a view descriptor; its arrays remain owned by the batch.
/// # Safety
/// `batch` must be live; `view` must point to writable aligned View storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmr_coordinate_batch_view(batch: *const Batch, view: *mut View) -> bool {
    if batch.is_null() || view.is_null() || !view.is_aligned() {
        return false;
    }
    // SAFETY: Caller promises live storage for both arguments.
    let batch = unsafe { &*batch };
    unsafe {
        view.write(View {
            journeys: batch.journeys.as_ptr(),
            journey_count: batch.journeys.len(),
            legs: batch.legs.as_ptr(),
            leg_count: batch.legs.len(),
            errors: batch.errors.as_ptr(),
            error_bytes: batch.errors.len(),
            error: batch
                .error
                .as_ref()
                .map_or(std::ptr::null(), |e| e.as_ptr()),
        });
    }
    true
}
/// Release a batch exactly once. Null is permitted; it is independent of stream/engine lifetime.
/// # Safety
/// Pointer must be null or an unfreed batch returned by this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmr_coordinate_batch_free(batch: *mut Batch) {
    if !batch.is_null() {
        drop(unsafe { Box::from_raw(batch) });
    }
}
/// Cancel queued work and wait for active searches, then release the stream exactly once.
/// # Safety
/// Pointer must be null or an unfreed session, exclusively accessed during close.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmr_coordinate_stream_close(session: *mut Session) {
    if !session.is_null() {
        drop(unsafe { Box::from_raw(session) });
    }
}
