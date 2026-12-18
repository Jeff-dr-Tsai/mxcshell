use std::mem;

use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME, HANDLE, WAIT_OBJECT_0},
    System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        SystemInformation::{GetSystemTimePreciseAsFileTime, GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{
            GetCurrentProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            WaitForSingleObject,
        },
    },
};

pub fn startup_ms() -> Option<f64> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let mut now = FILETIME::default();
    unsafe {
        if GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        ) == 0
        {
            return None;
        }
        GetSystemTimePreciseAsFileTime(&mut now);
    }
    fn ticks(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }
    ticks(now)
        .checked_sub(ticks(creation))
        .map(|elapsed| elapsed as f64 / 10_000.0)
}

pub fn used_memory() -> Option<i64> {
    let mut status = MEMORYSTATUSEX {
        dwLength: mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0)
        .then(|| (status.ullTotalPhys - status.ullAvailPhys) as i64)
}

pub fn controller_memory() -> Option<usize> {
    working_set(unsafe { GetCurrentProcess() })
}

pub struct WorkerHandle(HANDLE);

impl WorkerHandle {
    pub fn open(pid: u32) -> Option<Self> {
        const SYNCHRONIZE: u32 = 0x0010_0000;
        let handle =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
        (!handle.is_null()).then(|| Self(handle))
    }

    pub fn working_set(&self) -> Option<usize> {
        working_set(self.0)
    }

    pub fn exited(&self) -> bool {
        (unsafe { WaitForSingleObject(self.0, 0) }) == WAIT_OBJECT_0
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn working_set(handle: HANDLE) -> Option<usize> {
    let size = mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    (unsafe { K32GetProcessMemoryInfo(handle, &mut counters, size) } != 0)
        .then_some(counters.WorkingSetSize)
}
