//! Windows-only, one-shot LX worker. Never fall back to a normal process.
use std::{
    fs::File,
    io::{self, Read, Write},
    mem::{size_of, zeroed},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
    sync::mpsc,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0,
    },
    Security::{
        EqualSid, FreeSid, GetTokenInformation,
        Isolation::{CreateAppContainerProfile, DeleteAppContainerProfile},
        PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES, TOKEN_APPCONTAINER_INFORMATION,
        TOKEN_GROUPS, TOKEN_QUERY, TokenAppContainerSid, TokenCapabilities, TokenIsAppContainer,
        TokenIsLessPrivilegedAppContainer,
    },
    System::{
        JobObjects::*, Pipes::CreatePipe, SystemInformation::GetSystemDirectoryW, Threading::*,
    },
};

const MAX_IN: usize = 2 * 1024 * 1024;
const MAX_OUT: usize = 64 * 1024;
const LIMIT: Duration = Duration::from_secs(8);
const FAIL: &str = "无法创建或验证 LX 插件的 Windows 隔离进程；未运行插件。";
const TIMEOUT: &str = "LX 插件执行超时，已停止隔离进程。";
const IO: &str = "LX 隔离进程没有返回有效结果。";
const WORKER: &str = "--kumori-lx-worker";

// Windows SDK: PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT and
// PROCESS_CREATION_CHILD_PROCESS_RESTRICTED, respectively. Their value is 1
// for two distinct documented attributes.
const LPAC: u32 = 1;
const NO_CHILD: u32 = 1;

fn nt(handle: HANDLE) -> Result<OwnedHandle, String> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        Err(FAIL.into())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }
}

struct Profile {
    name: Vec<u16>,
    sid: PSID,
}
impl Profile {
    fn create() -> Result<Self, String> {
        // A distinct profile for each invocation. Never reuse an existing
        // profile that may have been modified or granted loopback access.
        let name = format!("Kumori.LX.{:032x}", rand::random::<u128>());
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let label: Vec<u16> = "Kumori LX isolated worker"
            .encode_utf16()
            .chain([0])
            .collect();
        let mut sid = null_mut();
        let hr = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                label.as_ptr(),
                label.as_ptr(),
                null(),
                0,
                &mut sid,
            )
        };
        if hr != 0 || sid.is_null() {
            if !sid.is_null() {
                unsafe {
                    FreeSid(sid);
                }
            }
            return Err(FAIL.into());
        }
        Ok(Self { name, sid })
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        unsafe {
            FreeSid(self.sid);
            // Do not fall back to profile reuse on cleanup failure.
            DeleteAppContainerProfile(self.name.as_ptr());
        }
    }
}

struct Attributes {
    words: Vec<usize>,
}
impl Attributes {
    fn new(count: u32) -> Result<Self, String> {
        let mut bytes = 0;
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), count, 0, &mut bytes);
        }
        if bytes == 0 || bytes > 64 * 1024 {
            return Err(FAIL.into());
        }
        let mut words = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        if unsafe {
            InitializeProcThreadAttributeList(words.as_mut_ptr().cast(), count, 0, &mut bytes)
        } == 0
        {
            return Err(FAIL.into());
        }
        Ok(Self { words })
    }
    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.words.as_mut_ptr().cast()
    }
    fn set<T>(&mut self, key: u32, value: &T) -> Result<(), String> {
        if unsafe {
            UpdateProcThreadAttribute(
                self.ptr(),
                0,
                key as usize,
                (value as *const T).cast(),
                size_of::<T>(),
                null_mut(),
                null(),
            )
        } == 0
        {
            Err(FAIL.into())
        } else {
            Ok(())
        }
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.ptr()) }
    }
}

fn channels(child_reads: bool) -> Result<(OwnedHandle, OwnedHandle), String> {
    let mut read = null_mut();
    let mut write = null_mut();
    let inherit = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    if unsafe { CreatePipe(&mut read, &mut write, &inherit, 0) } == 0 {
        return Err(FAIL.into());
    }
    let read = nt(read)?;
    let write = nt(write)?;
    let (parent, child) = if child_reads {
        (write, read)
    } else {
        (read, write)
    };
    if unsafe { SetHandleInformation(parent.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) } == 0 {
        return Err(FAIL.into());
    }
    Ok((parent, child))
}

fn make_job() -> Result<OwnedHandle, String> {
    let job = nt(unsafe { CreateJobObjectW(null(), null()) })?;
    let mut limit = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limit.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_JOB_MEMORY
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    limit.BasicLimitInformation.ActiveProcessLimit = 1;
    limit.ProcessMemoryLimit = 128 * 1024 * 1024;
    limit.JobMemoryLimit = 128 * 1024 * 1024;
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limit as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } == 0
    {
        return Err(FAIL.into());
    }
    Ok(job)
}

fn appcontainer(process: HANDLE, expected_sid: Option<PSID>) -> bool {
    let mut token = null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let Ok(token) = nt(token) else { return false };
    let token = token.as_raw_handle();
    let mut length = 0;
    for class in [TokenIsAppContainer, TokenIsLessPrivilegedAppContainer] {
        let mut flag = 0u32;
        if unsafe {
            GetTokenInformation(
                token,
                class,
                (&mut flag as *mut u32).cast(),
                size_of::<u32>() as u32,
                &mut length,
            )
        } == 0
            || flag != 1
        {
            return false;
        }
    }
    let mut groups = TOKEN_GROUPS::default();
    if unsafe {
        GetTokenInformation(
            token,
            TokenCapabilities,
            (&mut groups as *mut TOKEN_GROUPS).cast(),
            size_of::<TOKEN_GROUPS>() as u32,
            &mut length,
        )
    } == 0
        || groups.GroupCount != 0
    {
        return false;
    }
    if let Some(expected) = expected_sid {
        let mut capacity = 0;
        unsafe {
            GetTokenInformation(token, TokenAppContainerSid, null_mut(), 0, &mut capacity);
        }
        if capacity < size_of::<TOKEN_APPCONTAINER_INFORMATION>() as u32 || capacity > 1024 {
            return false;
        }
        let mut buf = vec![0usize; (capacity as usize).div_ceil(size_of::<usize>())];
        if unsafe {
            GetTokenInformation(
                token,
                TokenAppContainerSid,
                buf.as_mut_ptr().cast(),
                capacity,
                &mut length,
            )
        } == 0
        {
            return false;
        }
        let result = unsafe { &*buf.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>() };
        if result.TokenAppContainer.is_null()
            || unsafe { EqualSid(result.TokenAppContainer, expected) } == 0
        {
            return false;
        }
    }
    true
}

pub(super) fn verify_worker() -> bool {
    let process = unsafe { GetCurrentProcess() };
    let mut in_job = 0;
    if unsafe { IsProcessInJob(process, null_mut(), &mut in_job) } == 0
        || in_job == 0
        || !appcontainer(process, None)
    {
        return false;
    }
    // Query the job associated with the current process without opening it:
    // verify that a caller did not merely create an unbounded LPAC job.
    let mut actual = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    let wanted = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_JOB_MEMORY
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
    (unsafe {
        QueryInformationJobObject(
            null_mut(),
            JobObjectExtendedLimitInformation,
            (&mut actual as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            null_mut(),
        )
    }) != 0
        && (actual.BasicLimitInformation.LimitFlags & wanted) == wanted
        && actual.BasicLimitInformation.ActiveProcessLimit == 1
        && (1..=128 * 1024 * 1024).contains(&actual.JobMemoryLimit)
        && (1..=128 * 1024 * 1024).contains(&actual.ProcessMemoryLimit)
}

struct Worker {
    process: OwnedHandle,
    job: OwnedHandle,
}
impl Drop for Worker {
    fn drop(&mut self) {
        unsafe {
            TerminateJobObject(self.job.as_raw_handle(), 1);
            // Also terminates an unassigned suspended worker.
            TerminateProcess(self.process.as_raw_handle(), 1);
            WaitForSingleObject(self.process.as_raw_handle(), 1500);
        }
    }
}

fn read_frame(mut source: impl Read) -> io::Result<Vec<u8>> {
    let mut header = [0; 4];
    source.read_exact(&mut header)?;
    let len = u32::from_le_bytes(header) as usize;
    if !(1..=MAX_OUT).contains(&len) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut frame = vec![0; len];
    source.read_exact(&mut frame)?;
    let mut tail = [0];
    if source.read(&mut tail)? != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(frame)
}

pub(super) fn run(input: &[u8]) -> Result<Vec<u8>, String> {
    if !(1..=MAX_IN).contains(&input.len()) || std::str::from_utf8(input).is_err() {
        return Err("LX 插件请求超过允许的大小或格式不正确。".into());
    }
    let profile = Profile::create()?;
    let job = make_job()?;
    let (stdin_parent, stdin_child) = channels(true)?;
    let (stdout_parent, stdout_child) = channels(false)?;
    let (stderr_parent, stderr_child) = channels(false)?;
    // No inherited shell or COM handles. If a half-created worker writes any
    // stderr, the parent does not consume it and the absolute timeout kills it.
    let allowed = [
        stdin_child.as_raw_handle(),
        stdout_child.as_raw_handle(),
        stderr_child.as_raw_handle(),
    ];
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: profile.sid,
        Capabilities: null_mut(),
        CapabilityCount: 0,
        Reserved: 0,
    };
    let mut attrs = Attributes::new(4)?;
    attrs.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &security)?;
    attrs.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &allowed)?;
    attrs.set(PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY, &LPAC)?;
    attrs.set(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &NO_CHILD)?;
    let mut si: STARTUPINFOEXW = unsafe { zeroed() };
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = allowed[0];
    si.StartupInfo.hStdOutput = allowed[1];
    si.StartupInfo.hStdError = allowed[2];
    si.lpAttributeList = attrs.ptr();
    let path = std::env::current_exe().map_err(|_| FAIL.to_owned())?;
    let image: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    if image[..image.len() - 1]
        .iter()
        .any(|&c| c == u16::from(b'"') || c == 0)
    {
        return Err(FAIL.into());
    }
    let mut command: Vec<u16> = [u16::from(b'"')]
        .into_iter()
        .chain(image[..image.len() - 1].iter().copied())
        .chain("\" ".encode_utf16())
        .chain(WORKER.encode_utf16())
        .chain([0])
        .collect();
    let mut working_directory = vec![0u16; 32768];
    let n = unsafe {
        GetSystemDirectoryW(
            working_directory.as_mut_ptr(),
            working_directory.len() as u32,
        )
    };
    if n == 0 || n as usize >= working_directory.len() {
        return Err(FAIL.into());
    }
    let environment = [0u16, 0];
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    let flags = CREATE_SUSPENDED
        | CREATE_NO_WINDOW
        | CREATE_UNICODE_ENVIRONMENT
        | EXTENDED_STARTUPINFO_PRESENT;
    let result = unsafe {
        CreateProcessW(
            image.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            flags,
            environment.as_ptr().cast(),
            working_directory.as_ptr(),
            &si.StartupInfo,
            &mut pi,
        )
    };
    if result == 0 {
        return Err(FAIL.into());
    }
    let worker = Worker {
        process: nt(pi.hProcess)?,
        job,
    };
    let thread = nt(pi.hThread)?;
    if unsafe {
        AssignProcessToJobObject(worker.job.as_raw_handle(), worker.process.as_raw_handle())
    } == 0
        || !appcontainer(worker.process.as_raw_handle(), Some(profile.sid))
    {
        return Err(FAIL.into());
    }
    drop((stdin_child, stdout_child, stderr_child, stderr_parent));
    let input = input.to_vec();
    let (tx, rx) = mpsc::sync_channel(1);
    let (tx_read, rx_read) = mpsc::sync_channel(1);
    let deadline = Instant::now() + LIMIT;
    std::thread::Builder::new()
        .name("lx-sandbox-write".into())
        .spawn(move || {
            let mut io = File::from(stdin_parent);
            let result = io
                .write_all(&(input.len() as u32).to_le_bytes())
                .and_then(|_| io.write_all(&input));
            drop(io);
            let _ = tx.send(result);
        })
        .map_err(|_| FAIL.to_owned())?;
    std::thread::Builder::new()
        .name("lx-sandbox-read".into())
        .spawn(move || {
            let _ = tx_read.send(read_frame(File::from(stdout_parent)));
        })
        .map_err(|_| FAIL.to_owned())?;
    if unsafe { ResumeThread(thread.as_raw_handle()) } != 1 {
        return Err(FAIL.into());
    }
    let time = || deadline.saturating_duration_since(Instant::now());
    rx.recv_timeout(time())
        .map_err(|e| {
            if e == mpsc::RecvTimeoutError::Timeout {
                TIMEOUT
            } else {
                IO
            }
        })?
        .map_err(|_| IO.to_owned())?;
    let result = rx_read
        .recv_timeout(time())
        .map_err(|e| {
            if e == mpsc::RecvTimeoutError::Timeout {
                TIMEOUT
            } else {
                IO
            }
        })?
        .map_err(|_| IO.to_owned())?;
    if unsafe { WaitForSingleObject(worker.process.as_raw_handle(), time().as_millis() as u32) }
        != WAIT_OBJECT_0
    {
        return Err(TIMEOUT.into());
    }
    let mut exit = 1;
    if unsafe { GetExitCodeProcess(worker.process.as_raw_handle(), &mut exit) } == 0 || exit != 0 {
        return Err(IO.into());
    }
    std::str::from_utf8(&result).map_err(|_| IO)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normal_process_cannot_enter_worker() {
        assert!(!verify_worker());
    }
    #[test]
    fn protocol_rejects_oversized_empty_truncated_and_trailing_results() {
        assert_eq!(read_frame(&b"\x02\0\0\0{}"[..]).unwrap(), b"{}");
        for bytes in [
            &b"\x01\0\0\0{}"[..],
            &b"\x02\0\0\0{"[..],
            &b"\0\0\0\0"[..],
            &b"\x01\0\x01\0"[..],
        ] {
            assert!(read_frame(bytes).is_err());
        }
    }
}
