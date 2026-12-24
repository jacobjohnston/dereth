//! Not ACE: hands the memory the system allocator has freed back to the system, which otherwise
//! keeps it counted against the server after an empty world drops its caches.

#[cfg(target_os = "macos")]
extern "C" {
    fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
extern "C" {
    fn malloc_trim(pad: usize) -> i32;
}

/// Releases what it can; answers the bytes released where the system says (macOS), else 0.
#[must_use]
pub fn release() -> usize {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: no pointers are read; a null zone means every zone and a goal of 0 asks for
        // all that can be released.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) }
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: no pointers; keeps no padding at the top of the heap.
        unsafe { malloc_trim(0) };
        0
    }
    #[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))))]
    {
        0
    }
}
