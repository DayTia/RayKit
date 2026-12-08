//! Local Windows GPU counters for the exact process owned by the render worker.
#[cfg(any(windows, test))]
fn instance_matches(path: &str, prefix: &str) -> bool {
    path.rsplit_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .is_some_and(|(instance, _)| {
            instance
                .strip_prefix(prefix)
                .is_some_and(|suffix| suffix.starts_with("luid_"))
        })
}

#[cfg(windows)]
pub use windows::Sampler;

#[cfg(windows)]
mod windows {
    use super::instance_matches;
    use std::{
        collections::HashMap,
        mem::size_of,
        ptr,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::System::Performance::*;

    const UTIL: &str = r"\GPU Engine(*)\Utilization Percentage";
    const MEMORY: &str = r"\GPU Process Memory(*)\Dedicated Usage";
    const MAX_INFO_BYTES: usize = 64 * 1024;
    const MAX_LIST_UNITS: usize = 256 * 1024;
    const MAX_PID_COUNTERS: usize = 128;
    const REFRESH: Duration = Duration::from_secs(3);

    struct Query(isize);
    impl Query {
        fn new() -> Option<Self> {
            let mut handle = 0;
            (unsafe { PdhOpenQueryW(ptr::null(), 0, &mut handle) } == 0 && handle != 0)
                .then_some(Self(handle))
        }
    }
    impl Drop for Query {
        fn drop(&mut self) {
            unsafe { PdhCloseQuery(self.0) };
        }
    }

    fn locate(query: &Query, english: &str) -> Option<Vec<u16>> {
        let english: Vec<_> = english.encode_utf16().chain([0]).collect();
        let mut template = 0;
        if unsafe { PdhAddEnglishCounterW(query.0, english.as_ptr(), 0, &mut template) } != 0 {
            return None;
        }
        let result = (|| {
            let mut bytes = 0;
            if unsafe { PdhGetCounterInfoW(template, 0, &mut bytes, ptr::null_mut()) }
                != PDH_MORE_DATA
                || !(size_of::<PDH_COUNTER_INFO_W>()..=MAX_INFO_BYTES).contains(&(bytes as usize))
            {
                return None;
            }
            // The structure returned by PDH contains pointer-sized fields, so use an aligned buffer.
            let mut backing = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
            let info = backing.as_mut_ptr().cast::<PDH_COUNTER_INFO_W>();
            if unsafe { PdhGetCounterInfoW(template, 0, &mut bytes, info) } != 0 {
                return None;
            }
            let full = unsafe { (*info).szFullPath };
            let base = backing.as_ptr() as usize;
            let offset = (full as usize).checked_sub(base)?;
            let capacity = backing.len() * size_of::<usize>();
            if offset % 2 != 0 || offset >= capacity {
                return None;
            }
            // Use provenance from backing rather than the foreign pointer.
            let remaining = unsafe {
                std::slice::from_raw_parts(
                    backing.as_ptr().cast::<u16>().add(offset / 2),
                    (capacity - offset) / 2,
                )
            };
            let end = remaining.iter().position(|&ch| ch == 0)?;
            Some(remaining[..=end].to_vec())
        })();
        unsafe { PdhRemoveCounter(template) };
        result
    }

    fn paths(template: &[u16], prefix: &str) -> Option<Vec<String>> {
        let mut units = 0;
        if unsafe {
            PdhExpandWildCardPathW(
                ptr::null(),
                template.as_ptr(),
                ptr::null_mut(),
                &mut units,
                PDH_REFRESHCOUNTERS,
            )
        } != PDH_MORE_DATA
            || !(2..=MAX_LIST_UNITS).contains(&(units as usize))
        {
            return None;
        }
        let mut data = vec![0; units as usize];
        if unsafe {
            PdhExpandWildCardPathW(
                ptr::null(),
                template.as_ptr(),
                data.as_mut_ptr(),
                &mut units,
                0,
            )
        } != 0
        {
            return None;
        }
        let selected: Vec<_> = data
            .split(|&c| c == 0)
            .take_while(|s| !s.is_empty())
            .filter_map(|s| String::from_utf16(s).ok())
            .filter(|path| instance_matches(path, prefix))
            .take(MAX_PID_COUNTERS + 1)
            .collect();
        (selected.len() <= MAX_PID_COUNTERS).then_some(selected)
    }

    fn sync_counters(
        query: &Query,
        template: &[u16],
        prefix: &str,
        counters: &mut HashMap<String, isize>,
    ) {
        let Some(paths) = paths(template, prefix) else {
            counters.drain().for_each(|(_, handle)| {
                unsafe { PdhRemoveCounter(handle) };
            });
            return;
        };
        counters.retain(|path, handle| {
            let keep = paths.contains(path);
            if !keep {
                unsafe { PdhRemoveCounter(*handle) };
            }
            keep
        });
        for path in paths {
            if counters.contains_key(&path) {
                continue;
            }
            let w: Vec<_> = path.encode_utf16().chain([0]).collect();
            let mut handle = 0;
            if unsafe { PdhAddCounterW(query.0, w.as_ptr(), 0, &mut handle) } == 0 {
                counters.insert(path, handle);
            }
        }
    }

    fn value(handle: isize, format: PDH_FMT) -> Option<PDH_FMT_COUNTERVALUE> {
        // PDH fills the out param before returning success; the union is only read
        // through the member corresponding to the requested format.
        let mut out: PDH_FMT_COUNTERVALUE = unsafe { std::mem::zeroed() };
        if unsafe { PdhGetFormattedCounterValue(handle, format, ptr::null_mut(), &mut out) } != 0
            || !matches!(out.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA)
        {
            return None;
        }
        Some(out)
    }

    pub struct Sampler {
        query: Query,
        pid_prefix: String,
        util_template: Option<Vec<u16>>,
        memory_template: Option<Vec<u16>>,
        util: HashMap<String, isize>,
        memory: HashMap<String, isize>,
        next_discovery: Instant,
    }

    impl Sampler {
        pub fn new(pid: u32) -> Option<Self> {
            let query = Query::new()?;
            let util_template = locate(&query, UTIL);
            let memory_template = locate(&query, MEMORY);
            if util_template.is_none() && memory_template.is_none() {
                return None;
            }
            Some(Self {
                query,
                pid_prefix: format!("pid_{pid}_"),
                util_template,
                memory_template,
                util: HashMap::new(),
                memory: HashMap::new(),
                next_discovery: Instant::now(),
            })
        }

        pub fn read(&mut self, now: Instant) -> (Option<f32>, Option<u64>) {
            if now >= self.next_discovery {
                self.next_discovery = now + REFRESH;
                for (template, counters) in [
                    (self.util_template.as_deref(), &mut self.util),
                    (self.memory_template.as_deref(), &mut self.memory),
                ] {
                    if let Some(template) = template {
                        sync_counters(&self.query, template, &self.pid_prefix, counters);
                    }
                }
            }
            if self.util.is_empty() && self.memory.is_empty() {
                return (None, None);
            }
            if unsafe { PdhCollectQueryData(self.query.0) } != 0 {
                return (None, None);
            }
            let busiest = self
                .util
                .values()
                .filter_map(|&handle| {
                    let v = unsafe { value(handle, PDH_FMT_DOUBLE)?.Anonymous.doubleValue };
                    (v.is_finite() && v >= 0.).then_some(v.clamp(0., 100.) as f32)
                })
                .reduce(f32::max);
            // Dedicated usage has a separate PID+adapter entry. Don't include
            // shared system memory or sum neighboring processes' allocations.
            let mut bytes = None::<u64>;
            for handle in self.memory.values() {
                let Some(item) = value(*handle, PDH_FMT_LARGE) else {
                    continue;
                };
                if let Ok(v) = u64::try_from(unsafe { item.Anonymous.largeValue }) {
                    let Some(sum) = bytes.unwrap_or(0).checked_add(v) else {
                        return (busiest, None);
                    };
                    bytes = Some(sum);
                }
            }
            (busiest, bytes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_only_the_owned_pid_and_known_instance_shape() {
        let prefix = "pid_42_";
        assert!(instance_matches(
            r"\GPU Engine(pid_42_luid_0x0_0x4_phys_0_eng_1_engtype_3D)\Utilization Percentage",
            prefix
        ));
        assert!(instance_matches(
            r"\\NODE\GPU Process Memory(pid_42_luid_0x0_0x4_phys_0)\Dedicated Usage",
            prefix
        ));
        assert!(!instance_matches(
            r"\GPU Engine(pid_420_luid_0_0_phys_0_eng_1)\Usage",
            prefix
        ));
        assert!(!instance_matches(
            r"\GPU Engine(other_pid_42_luid_0_0_phys_0)\Usage",
            prefix
        ));
        assert!(!instance_matches(
            r"\GPU Engine(pid_42_unsupported)\Usage",
            prefix
        ));
    }
}
