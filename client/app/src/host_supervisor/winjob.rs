//! Windows Job Object (`KILL_ON_JOB_CLOSE`) wrapper so supervised `host-server` dies on parent crash.

use anyhow::{Context, Result};

/// Windows Job Object that kills members when the last handle closes (parent crash).
pub(super) struct JobObject {
    handle: ffi::Handle,
}

// SAFETY: exclusive ownership of the job HANDLE; CloseHandle/assign are thread-safe for our use.
unsafe impl Send for JobObject {}

impl JobObject {
    pub(super) fn create() -> Result<Self> {
        Ok(Self {
            handle: ffi::create_kill_on_close_job()
                .context("create Windows Job Object for host-server")?,
        })
    }

    pub(super) fn assign_pid(&self, pid: u32) -> Result<()> {
        ffi::assign_pid(self.handle, pid).context("AssignProcessToJobObject(host)")
    }
}

impl Drop for JobObject {
    fn drop(&mut self) {
        // Prefer CloseHandle only after KILL_ON_JOB_CLOSE is cleared. If disarm
        // fails, **leak** the handle until process exit instead of closing with
        // the flag still set (same class of exit AV we saw on Windows).
        if ffi::disarm_kill_on_close(self.handle) {
            ffi::close(self.handle);
        } else {
            log::warn!(
                "host supervisor: leaving job handle open (disarm failed; avoid CloseHandle+KILL_ON_JOB_CLOSE)"
            );
        }
        self.handle = std::ptr::null_mut();
    }
}

#[allow(
    non_snake_case,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    dead_code
)]
mod ffi {
    use anyhow::{bail, Result};
    use std::mem;

    pub type Handle = *mut core::ffi::c_void;
    type BOOL = i32;
    type DWORD = u32;

    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: DWORD = 0x0000_2000;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: DWORD = 9;
    const PROCESS_TERMINATE: DWORD = 0x0001;
    const PROCESS_SET_QUOTA: DWORD = 0x0100;
    const SYNCHRONIZE: DWORD = 0x0010_0000;

    #[repr(C)]
    struct IO_COUNTERS {
        ReadOperationCount: u64,
        WriteOperationCount: u64,
        OtherOperationCount: u64,
        ReadTransferCount: u64,
        WriteTransferCount: u64,
        OtherTransferCount: u64,
    }

    #[repr(C)]
    struct JOBOBJECT_BASIC_LIMIT_INFORMATION {
        PerProcessUserTimeLimit: i64,
        PerJobUserTimeLimit: i64,
        LimitFlags: DWORD,
        MinimumWorkingSetSize: usize,
        MaximumWorkingSetSize: usize,
        ActiveProcessLimit: DWORD,
        Affinity: usize,
        PriorityClass: DWORD,
        SchedulingClass: DWORD,
    }

    #[repr(C)]
    struct JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION,
        IoInfo: IO_COUNTERS,
        ProcessMemoryLimit: usize,
        JobMemoryLimit: usize,
        PeakProcessMemoryUsed: usize,
        PeakJobMemoryUsed: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attrs: *mut core::ffi::c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(
            job: Handle,
            info_class: DWORD,
            info: *mut core::ffi::c_void,
            info_len: DWORD,
        ) -> BOOL;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> BOOL;
        fn OpenProcess(access: DWORD, inherit: BOOL, pid: DWORD) -> Handle;
        fn CloseHandle(handle: Handle) -> BOOL;
        fn QueryInformationJobObject(
            job: Handle,
            info_class: DWORD,
            info: *mut core::ffi::c_void,
            info_len: DWORD,
            return_len: *mut DWORD,
        ) -> BOOL;
    }

    pub fn create_kill_on_close_job() -> Result<Handle> {
        // SAFETY: CreateJobObjectW with null name; failure → null handle.
        let handle = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
        if handle.is_null() {
            bail!(
                "CreateJobObjectW failed: {}",
                std::io::Error::last_os_error()
            );
        }
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                PerProcessUserTimeLimit: 0,
                PerJobUserTimeLimit: 0,
                LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                MinimumWorkingSetSize: 0,
                MaximumWorkingSetSize: 0,
                ActiveProcessLimit: 0,
                Affinity: 0,
                PriorityClass: 0,
                SchedulingClass: 0,
            },
            IoInfo: IO_COUNTERS {
                ReadOperationCount: 0,
                WriteOperationCount: 0,
                OtherOperationCount: 0,
                ReadTransferCount: 0,
                WriteTransferCount: 0,
                OtherTransferCount: 0,
            },
            ProcessMemoryLimit: 0,
            JobMemoryLimit: 0,
            PeakProcessMemoryUsed: 0,
            PeakJobMemoryUsed: 0,
        };
        // SAFETY: valid job handle; info matches JobObjectExtendedLimitInformation layout.
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &mut info as *mut _ as *mut _,
                mem::size_of_val(&info) as u32,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            // SAFETY: handle from CreateJobObjectW on this failure path.
            unsafe { CloseHandle(handle) };
            bail!("SetInformationJobObject(KILL_ON_JOB_CLOSE): {err}");
        }
        Ok(handle)
    }

    pub fn assign_pid(job: Handle, pid: u32) -> Result<()> {
        // SAFETY: OpenProcess with SYNCHRONIZE|PROCESS_SET_QUOTA|PROCESS_TERMINATE for job assign.
        let proc =
            unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE | SYNCHRONIZE, 0, pid) };
        if proc.is_null() {
            bail!(
                "OpenProcess(host pid={pid}): {}",
                std::io::Error::last_os_error()
            );
        }
        // SAFETY: both handles valid; AssignProcessToJobObject.
        let ok = unsafe { AssignProcessToJobObject(job, proc) };
        let assign_err = if ok == 0 {
            Some(std::io::Error::last_os_error())
        } else {
            None
        };
        // SAFETY: process handle from OpenProcess above.
        unsafe { CloseHandle(proc) };
        if let Some(err) = assign_err {
            bail!("AssignProcessToJobObject: {err}");
        }
        Ok(())
    }

    /// Clear `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Returns `true` when the flag is
    /// believed cleared and `CloseHandle` is safe to call.
    pub fn disarm_kill_on_close(job: Handle) -> bool {
        if job.is_null() {
            return true;
        }
        // SAFETY: POD Win32 struct; zeroed before QueryInformationJobObject fills it.
        let mut info = unsafe { mem::zeroed::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() };
        // SAFETY: valid job handle; buffer size matches JobObjectExtendedLimitInformation.
        let queried = unsafe {
            QueryInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &mut info as *mut _ as *mut _,
                mem::size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        } != 0;
        if !queried {
            log::warn!(
                "QueryInformationJobObject(job) failed: {} — not SetInformation (preserve other limits)",
                std::io::Error::last_os_error()
            );
            return false;
        }
        info.BasicLimitInformation.LimitFlags &= !JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: same layout / handle as create path; only LimitFlags bit cleared.
        let ok = unsafe {
            SetInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &mut info as *mut _ as *mut _,
                mem::size_of_val(&info) as u32,
            )
        };
        if ok == 0 {
            log::warn!(
                "SetInformationJobObject(clear KILL_ON_JOB_CLOSE) failed: {}",
                std::io::Error::last_os_error()
            );
            return false;
        }
        true
    }

    pub fn close(handle: Handle) {
        if !handle.is_null() {
            // SAFETY: handle owned by caller.
            unsafe { CloseHandle(handle) };
        }
    }
}
