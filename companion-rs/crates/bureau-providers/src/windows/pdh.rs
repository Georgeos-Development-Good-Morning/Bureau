//! A thin wrapper over the Performance Data Helper (PDH): open a query, add wildcard counters,
//! collect, read every instance's value. Counter names are the English ones on any Windows.

use windows::Win32::System::Performance::{
    PDH_CALC_NEGATIVE_DENOMINATOR, PDH_CALC_NEGATIVE_TIMEBASE, PDH_CSTATUS_NEW_DATA,
    PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
    PDH_HCOUNTER, PDH_HQUERY, PDH_INVALID_DATA, PDH_MORE_DATA, PDH_RAW_COUNTER_ITEM_W,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhGetRawCounterArrayW, PdhOpenQueryW,
};
use windows::core::{HSTRING, PCWSTR};

#[derive(Debug, PartialEq, Eq)]
pub enum PdhError {
    /// A rate counter needs two collections: nothing to say yet.
    NoDataYet,
    Failed(u32),
}

impl std::fmt::Display for PdhError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PdhError::NoDataYet => f.write_str("no data yet"),
            PdhError::Failed(code) => write!(f, "PDH error {code:#010x}"),
        }
    }
}

fn check(status: u32) -> Result<(), PdhError> {
    match status {
        0 => Ok(()),
        PDH_CALC_NEGATIVE_DENOMINATOR | PDH_CALC_NEGATIVE_TIMEBASE | PDH_INVALID_DATA => {
            Err(PdhError::NoDataYet)
        }
        other => Err(PdhError::Failed(other)),
    }
}

#[derive(Clone, Copy)]
pub struct Counter(PDH_HCOUNTER);

pub struct Query {
    handle: PDH_HQUERY,
    /// Storage for the arrays PDH fills in, kept between reads: after the first one an array of
    /// the same size is one call, not a size query, an allocation and a second call.
    scratch: Vec<u64>,
}

// SAFETY: a counter handle is only used with its own query, on the thread that owns that query.
unsafe impl Send for Counter {}

// SAFETY: a PDH query handle may be used from any thread as long as calls on it don't overlap;
// `Query` is only ever used through `&mut self`/`&self` from the one thread that owns it.
unsafe impl Send for Query {}

impl Query {
    pub fn open() -> Result<Self, PdhError> {
        let mut handle = PDH_HQUERY::default();
        // SAFETY: a null data source means the live system; `handle` is a valid out-pointer.
        check(unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) })?;
        Ok(Query {
            handle,
            scratch: Vec::new(),
        })
    }

    /// Adds a counter path such as `\GPU Engine(*)\Utilization Percentage`.
    pub fn add(&mut self, path: &str) -> Result<Counter, PdhError> {
        let mut counter = PDH_HCOUNTER::default();
        let path = HSTRING::from(path);
        // SAFETY: `self.0` is an open query; `path` is a NUL-terminated wide string that
        // outlives the call; `counter` is a valid out-pointer.
        check(unsafe { PdhAddEnglishCounterW(self.handle, &path, 0, &mut counter) })?;
        Ok(Counter(counter))
    }

    pub fn collect(&mut self) -> Result<(), PdhError> {
        // SAFETY: `self.0` is an open query.
        check(unsafe { PdhCollectQueryData(self.handle) })
    }

    /// The value of a counter that has one instance (no wildcard), as of the last `collect`.
    pub fn value(&self, counter: Counter) -> Result<f64, PdhError> {
        let mut v = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: `counter` belongs to this query; `v` is a valid out-pointer.
        check(unsafe { PdhGetFormattedCounterValue(counter.0, PDH_FMT_DOUBLE, None, &mut v) })?;
        if v.CStatus != PDH_CSTATUS_VALID_DATA && v.CStatus != PDH_CSTATUS_NEW_DATA {
            return Err(PdhError::NoDataYet);
        }
        // SAFETY: the value was requested as PDH_FMT_DOUBLE, so `doubleValue` is the active field.
        Ok(unsafe { v.Anonymous.doubleValue })
    }

    /// Room for `bytes` more than PDH said it needs: the list of instances grows and shrinks
    /// between reads (processes come and go), and a buffer that is a little too big is cheaper
    /// than asking again.
    fn reserve(&mut self, bytes: u32) {
        let words = (bytes as usize + bytes as usize / 4).div_ceil(8) + 1;
        self.scratch.clear();
        self.scratch.resize(words, 0);
    }

    /// Every instance of a wildcard counter with its value, as of the last `collect`.
    pub fn values(&mut self, counter: Counter) -> Result<Vec<(String, f64)>, PdhError> {
        let mut count = 0u32;
        for _ in 0..4 {
            if self.scratch.is_empty() {
                // The first read: ask PDH how much room it needs.
                let mut bytes = 0u32;
                // SAFETY: a null buffer with size 0 asks PDH for the needed size; the
                // out-pointers are valid.
                let status = unsafe {
                    PdhGetFormattedCounterArrayW(
                        counter.0,
                        PDH_FMT_DOUBLE,
                        &mut bytes,
                        &mut count,
                        None,
                    )
                };
                if status != PDH_MORE_DATA {
                    check(status)?;
                    return Ok(Vec::new()); // success with a zero size: no instances
                }
                self.reserve(bytes);
            }
            // 8-aligned storage for the items and the names PDH puts after them.
            let items = self
                .scratch
                .as_mut_ptr()
                .cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let mut capacity = (self.scratch.len() * 8) as u32;
            // SAFETY: `items` points to `capacity` writable, 8-aligned bytes; PDH fills `count`
            // items and the strings they point at inside that same buffer.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    counter.0,
                    PDH_FMT_DOUBLE,
                    &mut capacity,
                    &mut count,
                    Some(items),
                )
            };
            if status == PDH_MORE_DATA {
                self.reserve(capacity);
                continue;
            }
            check(status)?;
            // SAFETY: on success `items[..count]` are initialized by PDH inside `scratch`, which
            // is alive and not touched until the end of this block.
            let list = unsafe { std::slice::from_raw_parts(items, count as usize) };
            let mut out = Vec::with_capacity(list.len());
            for item in list {
                let status = item.FmtValue.CStatus;
                if status != PDH_CSTATUS_VALID_DATA && status != PDH_CSTATUS_NEW_DATA {
                    continue;
                }
                // SAFETY: the name is a NUL-terminated wide string inside `scratch`; the value
                // was requested as PDH_FMT_DOUBLE, so `doubleValue` is the active field.
                let (name, value) = unsafe {
                    (
                        item.szName.to_string().unwrap_or_default(),
                        item.FmtValue.Anonymous.doubleValue,
                    )
                };
                out.push((name, value));
            }
            return Ok(out);
        }
        Err(PdhError::Failed(PDH_MORE_DATA))
    }

    /// The instance names of a wildcard counter after one `collect`. A rate counter has no value
    /// yet, but PDH lists its instances: this is how to see what exists without waiting for a
    /// second sample.
    pub fn instances(&mut self, counter: Counter) -> Result<Vec<String>, PdhError> {
        let mut count = 0u32;
        let mut bytes = 0u32;
        for _ in 0..4 {
            self.reserve(bytes);
            let items = self.scratch.as_mut_ptr().cast::<PDH_RAW_COUNTER_ITEM_W>();
            let mut capacity = if bytes == 0 {
                0
            } else {
                (self.scratch.len() * 8) as u32
            };
            // SAFETY: with size 0 and no buffer PDH only reports the size it needs; otherwise
            // `items` points to `capacity` writable, 8-aligned bytes inside `scratch`.
            let status = unsafe {
                PdhGetRawCounterArrayW(
                    counter.0,
                    &mut capacity,
                    &mut count,
                    (bytes != 0).then_some(items),
                )
            };
            if status == PDH_MORE_DATA {
                bytes = capacity;
                continue;
            }
            check(status)?;
            if bytes == 0 {
                return Ok(Vec::new()); // success with a zero size: no instances
            }
            // SAFETY: on success `items[..count]` are initialized by PDH inside `scratch`.
            let list = unsafe { std::slice::from_raw_parts(items, count as usize) };
            // SAFETY: each name is a NUL-terminated wide string inside `scratch`.
            return Ok(list
                .iter()
                .map(|i| unsafe { i.szName.to_string().unwrap_or_default() })
                .collect());
        }
        Err(PdhError::Failed(PDH_MORE_DATA))
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an open query, closed once here.
        let _ = unsafe { PdhCloseQuery(self.handle) };
    }
}
