//! Ties every process the server starts to the life of the server, and ends all of one terminal at once.

use std::{io, mem::size_of, os::windows::io::RawHandle, ptr};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
            JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
        Threading::{GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

/// Puts this process in a new job. Later children join it by themselves, so there is no moment in
/// which a child is outside. Windows closes the last handle when this process ends in any way,
/// also by a force-kill, and then ends everything left in the job.
pub fn kill_children_on_exit() -> io::Result<()> {
    // SAFETY: takes no pointers.
    let job = with_limits(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, unsafe {
        GetCurrentProcess()
    })?;
    // Left open on purpose: closing it would end this process.
    std::mem::forget(job);
    Ok(())
}

/// A process and all that it starts from here on. Dropping this ends nothing.
pub struct Group(HANDLE);

// SAFETY: a job handle may be used from any thread.
unsafe impl Send for Group {}
unsafe impl Sync for Group {}

impl Group {
    pub fn of(process: RawHandle) -> io::Result<Self> {
        with_limits(0, process)
    }

    /// None if the process has ended or may not be asked.
    pub fn has(&self, pid: u32) -> Option<bool> {
        // SAFETY: a plain call; the handle is closed below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return None;
        }
        let mut inside = 0;
        // SAFETY: both handles are open, and `inside` outlives the call.
        let asked = unsafe {
            let asked = IsProcessInJob(process, self.0, &raw mut inside);
            CloseHandle(process);
            asked
        };
        (asked != 0).then_some(inside != 0)
    }

    pub fn end(&self) {
        // SAFETY: the handle is open as long as `self`.
        unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: nothing else closes this handle.
        unsafe { CloseHandle(self.0) };
    }
}

fn with_limits(flags: u32, process: HANDLE) -> io::Result<Group> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // BREAKAWAY_OK: a child may still start a process that explicitly asks to outlive us.
    limits.BasicLimitInformation.LimitFlags = flags | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
    // SAFETY: the pointers are null or point to `limits`, whose size is passed along.
    unsafe {
        let job = CreateJobObjectW(ptr::null(), ptr::null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let group = Group(job);
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
            || AssignProcessToJobObject(job, process) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(group)
    }
}
