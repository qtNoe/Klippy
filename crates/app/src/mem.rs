//! Memory of this process.
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Memory::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::GetCurrentProcess;

/// Give back what the heap keeps for later.
pub fn trim() {
    /// Version 1, no flags.
    const OPTIMIZE: [u32; 2] = [1, 0];
    // SAFETY: the structure is two numbers; it applies to all heaps of the process.
    unsafe {
        let _ = HeapSetInformation(None::<HANDLE>, HeapOptimizeResources, Some(OPTIMIZE.as_ptr() as _), size_of_val(&OPTIMIZE));
        if let Ok(h) = GetProcessHeap() {
            HeapCompact(h, HEAP_FLAGS(0));
        }
    }
}

/// Private bytes and working set.
pub fn used() -> (usize, usize) {
    let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    // SAFETY: the larger structure begins like the smaller one, and the size says which it is.
    unsafe {
        let _ = GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as _, c.cb);
    }
    (c.PrivateUsage, c.WorkingSetSize)
}
