//! Dashboard 用的行程與系統資源讀數(Win32;其他平台回傳 `None`)。

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Stats {
    /// 本行程的 working set(位元組)。
    pub used: u64,
    /// 系統的可用與全部實體記憶體。
    pub available: u64,
    pub total: u64,
    /// 本行程累計的 CPU 時間(100 ns,核心加使用者)。
    pub cpu_time: u64,
}

#[cfg(target_os = "windows")]
pub fn read() -> Option<Stats> {
    use std::ffi::c_void;
    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatus {
        length: u32,
        load: u32,
        total_phys: u64,
        avail_phys: u64,
        rest: [u64; 5],
    }
    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemory {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        rest: [usize; 6],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
        fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut ProcessMemory, cb: u32) -> i32;
        fn GetProcessTimes(process: *mut c_void, creation: *mut u64, exit: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    }
    let mut system = MemoryStatus { length: size_of::<MemoryStatus>() as u32, ..Default::default() };
    let mut own = ProcessMemory { cb: size_of::<ProcessMemory>() as u32, ..Default::default() };
    let (mut creation, mut exit, mut kernel, mut user) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: 結構的大小欄位已填好,指標都指向本函式的區域變數;`GetCurrentProcess` 是不需關閉的虛擬代碼。
    let ok = unsafe {
        let process = GetCurrentProcess();
        GlobalMemoryStatusEx(&mut system) != 0
            && K32GetProcessMemoryInfo(process, &mut own, own.cb) != 0
            && GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) != 0
    };
    ok.then_some(Stats { used: own.working_set as u64, available: system.avail_phys, total: system.total_phys, cpu_time: kernel + user })
}

#[cfg(not(target_os = "windows"))]
pub fn read() -> Option<Stats> {
    None
}
