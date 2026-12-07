//! User-session WGC helper & zero-copy DXGI shared-texture IPC bridge.
//!
//! Windows Graphics Capture (`Windows.Graphics.Capture`) cannot be activated
//! under `NT AUTHORITY\SYSTEM` (even in Session 1 with `ImpersonateLoggedOnUser`).
//! When RustDesk runs as an installed Windows service (`--server` as `SYSTEM`),
//! `WgcIpcCapturer` spawns a lightweight user-session child (`--wgc-helper`)
//! in the same session, captures via WGC in-process inside the user token,
//! copies frames into a 2-slot `D3D11_RESOURCE_MISC_SHARED` ring fenced by
//! `D3D11_QUERY_EVENT`, and hands frames zero-copy to `--server`'s `ID3D11Device`.
//!
//! All extra Win32 APIs (`advapi32`, `wtsapi32`, `userenv`, `kernel32`, `user32`)
//! are loaded dynamically via `LOAD_LIBRARY_SEARCH_SYSTEM32` so `Cargo.toml`
//! and `Cargo.lock` remain untouched and stripped Windows installs degrade cleanly.

use super::{
    wgc::{self, WgcCapturer},
    ComPtr,
};
use hbb_common::log;
use std::{
    env, io, mem, ptr,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
use winapi::{
    ctypes::c_void,
    shared::{
        dxgi::{
            CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIResource,
            IID_IDXGIFactory1, IID_IDXGIResource, DXGI_ADAPTER_DESC1, DXGI_OUTPUT_DESC,
        },
        dxgi1_2::{IDXGIOutput1, IID_IDXGIOutput1},
        dxgiformat::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM},
        dxgitype::DXGI_SAMPLE_DESC,
        guiddef::{GUID, REFIID},
        minwindef::{BOOL, DWORD, FALSE, HMODULE, LPCVOID, LPVOID, TRUE, UINT, WORD},
        ntdef::{HANDLE, LPCWSTR, LPWSTR},
        winerror::{HRESULT, S_OK},
    },
    um::{
        d3d11::{
            D3D11CreateDevice, ID3D11Asynchronous, ID3D11Device, ID3D11DeviceContext, ID3D11Query,
            ID3D11Resource, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_QUERY_DESC,
            D3D11_QUERY_EVENT, D3D11_RESOURCE_MISC_SHARED, D3D11_SDK_VERSION,
            D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, IID_ID3D11Texture2D,
        },
        d3dcommon::D3D_DRIVER_TYPE_UNKNOWN,
        errhandlingapi::GetLastError,
        libloaderapi::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
        unknwnbase::IUnknown,
        winuser::SetProcessDPIAware,
    },
};

const INVALID_HANDLE_VALUE: HANDLE = (-1isize) as HANDLE;
const PIPE_ACCESS_DUPLEX: DWORD = 0x0000_0003;
const FILE_FLAG_FIRST_PIPE_INSTANCE: DWORD = 0x0008_0000;
const FILE_FLAG_OVERLAPPED: DWORD = 0x4000_0000;
const PIPE_TYPE_BYTE: DWORD = 0x0000_0000;
const PIPE_READMODE_BYTE: DWORD = 0x0000_0000;
const PIPE_WAIT: DWORD = 0x0000_0000;
const PIPE_REJECT_REMOTE_CLIENTS: DWORD = 0x0000_0008;
const GENERIC_READ: DWORD = 0x8000_0000;
const GENERIC_WRITE: DWORD = 0x4000_0000;
const OPEN_EXISTING: DWORD = 3;
const CREATE_SUSPENDED: DWORD = 0x0000_0004;
const CREATE_UNICODE_ENVIRONMENT: DWORD = 0x0000_0400;
const CREATE_NO_WINDOW: DWORD = 0x0800_0000;
const STARTF_USESHOWWINDOW: DWORD = 0x0000_0001;
const SW_HIDE: WORD = 0;
const SDDL_REVISION_1: DWORD = 1;
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: i32 = 9;
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: DWORD = 0x0000_2000;
const TH32CS_SNAPPROCESS: DWORD = 0x0000_0002;
const PROCESS_QUERY_LIMITED_INFORMATION: DWORD = 0x1000;
const TOKEN_DUPLICATE: DWORD = 0x0002;
const TOKEN_QUERY: DWORD = 0x0008;
const TOKEN_ASSIGN_PRIMARY: DWORD = 0x0001;
const SECURITY_IMPERSONATION: i32 = 2;
const TOKEN_PRIMARY: i32 = 1;
const MAXIMUM_ALLOWED: DWORD = 0x0200_0000;
const ERROR_BROKEN_PIPE: DWORD = 109;
const ERROR_INSUFFICIENT_BUFFER: DWORD = 122;
const ERROR_PIPE_CONNECTED: DWORD = 535;
const ERROR_IO_PENDING: DWORD = 997;
const ERROR_NO_TOKEN: DWORD = 1008;
const WAIT_OBJECT_0: DWORD = 0;
const WAIT_TIMEOUT: DWORD = 258;
const S_FALSE_HR: i32 = 1;
const DXGI_ERROR_DEVICE_REMOVED: HRESULT = 0x887A_0005u32 as HRESULT;
const DXGI_ERROR_DEVICE_RESET: HRESULT = 0x887A_0007u32 as HRESULT;
const TOKEN_USER_CLASS: DWORD = 1;
const BCRYPT_USE_SYSTEM_PREFERRED_RNG: DWORD = 0x0000_0002;
const LOCAL_SYSTEM_SID: &str = "S-1-5-18";
const DUPLICATE_SAME_ACCESS: DWORD = 0x0000_0002;
const D3D11_RESOURCE_MISC_SHARED_NTHANDLE: UINT = 0x0000_0800;
const DXGI_SHARED_RESOURCE_READ: DWORD = 0x8000_0000;

// Verified against Windows SDK 10.0.22621.0 (dxgi1_2.h, d3d11_1.h).
const IDXGI_RESOURCE1_CREATE_SHARED_HANDLE_SLOT: usize = 13;
const ID3D11_DEVICE1_OPEN_SHARED_RESOURCE1_SLOT: usize = 48;
const IID_IDXGI_RESOURCE1: GUID = GUID {
    Data1: 0x3096_1379,
    Data2: 0x4609,
    Data3: 0x4a41,
    Data4: [0x99, 0x8e, 0x54, 0xfe, 0x56, 0x7e, 0xe0, 0xc1],
};
const IID_ID3D11_DEVICE1: GUID = GUID {
    Data1: 0xa04b_fb29,
    Data2: 0x08ef,
    Data3: 0x43d6,
    Data4: [0xa4, 0x9c, 0xa9, 0xbd, 0xbd, 0xcb, 0xe6, 0x86],
};

const HELPER_FLAG: &str = "--wgc-helper";
const HELPER_CONNECT_TIMEOUT_MS: u64 = 2500;
const FIRST_FRAME_MIN_WAIT_MS: u64 = 250;
const GPU_FENCE_TIMEOUT_MS: u64 = 150;
const MAX_ERR_MSG_LEN: usize = 256;

// Binary wire protocol tags.
const MSG_READY: u8 = 1;
const MSG_FRAME: u8 = 2;
const MSG_ERR: u8 = 3;
const MSG_CLOSED: u8 = 4;
const CMD_ACK: u8 = 1;
const CMD_HANDLES_OPENED: u8 = 2;

const READY_FLAG_HDR: u32 = 1 << 0;
const READY_FLAG_NTHANDLE: u32 = 1 << 1;

const READY_PAYLOAD_LEN: usize = 35; // after 1-byte tag (total 36B)
const FRAME_PAYLOAD_LEN: usize = 15; // after 1-byte tag (total 16B)
const CLOSED_PAYLOAD_LEN: usize = 3; // after 1-byte tag (total 4B)
const CMD_PACKET_LEN: usize = 4;

static PIPE_SEQ: AtomicU64 = AtomicU64::new(1);

// --- Win32 ABI Structs (verified against Windows SDK 10.0.22621.0) ---

#[allow(dead_code)]
#[repr(C)]
struct SecurityAttributes {
    n_length: DWORD,
    lp_security_descriptor: LPVOID,
    b_inherit_handle: BOOL,
}

#[allow(dead_code)]
#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: DWORD,
    offset_high: DWORD,
    h_event: HANDLE,
}

#[allow(dead_code)]
#[repr(C)]
struct StartupInfoW {
    cb: DWORD,
    lp_reserved: LPWSTR,
    lp_desktop: LPWSTR,
    lp_title: LPWSTR,
    dw_x: DWORD,
    dw_y: DWORD,
    dw_x_size: DWORD,
    dw_y_size: DWORD,
    dw_x_count_chars: DWORD,
    dw_y_count_chars: DWORD,
    dw_fill_attribute: DWORD,
    dw_flags: DWORD,
    w_show_window: WORD,
    cb_reserved2: WORD,
    lp_reserved2: *mut u8,
    h_std_input: HANDLE,
    h_std_output: HANDLE,
    h_std_error: HANDLE,
}

#[allow(dead_code)]
#[repr(C)]
struct ProcessInformation {
    h_process: HANDLE,
    h_thread: HANDLE,
    dw_process_id: DWORD,
    dw_thread_id: DWORD,
}

#[allow(dead_code)]
#[repr(C)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: DWORD,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: DWORD,
    affinity: usize,
    priority_class: DWORD,
    scheduling_class: DWORD,
}

#[allow(dead_code)]
#[repr(C)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[allow(dead_code)]
#[repr(C)]
struct JobObjectExtendedLimitInformation {
    basic_limit_information: JobObjectBasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[allow(dead_code)]
#[repr(C)]
struct ProcessEntry32W {
    dw_size: DWORD,
    cnt_usage: DWORD,
    th32_process_id: DWORD,
    th32_default_heap_id: usize,
    th32_module_id: DWORD,
    cnt_threads: DWORD,
    th32_parent_process_id: DWORD,
    pc_pri_class_base: i32,
    dw_flags: DWORD,
    sz_exe_file: [u16; 260],
}

#[allow(dead_code)]
#[repr(C)]
struct SidAndAttributes {
    sid: LPVOID,
    attributes: DWORD,
}

#[allow(dead_code)]
#[repr(C)]
struct TokenUser {
    user: SidAndAttributes,
}

// --- Dynamically Loaded Win32 APIs ---

type FnCloseHandle = unsafe extern "system" fn(HANDLE) -> BOOL;
type FnLocalFree = unsafe extern "system" fn(LPVOID) -> LPVOID;
type FnGetCurrentProcessId = unsafe extern "system" fn() -> DWORD;
type FnProcessIdToSessionId = unsafe extern "system" fn(DWORD, *mut DWORD) -> BOOL;
type FnCreateEventW =
    unsafe extern "system" fn(*mut SecurityAttributes, BOOL, BOOL, LPCWSTR) -> HANDLE;
type FnResetEvent = unsafe extern "system" fn(HANDLE) -> BOOL;
type FnWaitForSingleObject = unsafe extern "system" fn(HANDLE, DWORD) -> DWORD;
type FnWaitForMultipleObjects =
    unsafe extern "system" fn(DWORD, *const HANDLE, BOOL, DWORD) -> DWORD;
type FnCreateNamedPipeW = unsafe extern "system" fn(
    LPCWSTR,
    DWORD,
    DWORD,
    DWORD,
    DWORD,
    DWORD,
    DWORD,
    *mut SecurityAttributes,
) -> HANDLE;
type FnConnectNamedPipe = unsafe extern "system" fn(HANDLE, *mut Overlapped) -> BOOL;
type FnPeekNamedPipe = unsafe extern "system" fn(
    HANDLE,
    LPVOID,
    DWORD,
    *mut DWORD,
    *mut DWORD,
    *mut DWORD,
) -> BOOL;
type FnCreateFileW = unsafe extern "system" fn(
    LPCWSTR,
    DWORD,
    DWORD,
    *mut SecurityAttributes,
    DWORD,
    DWORD,
    HANDLE,
) -> HANDLE;
type FnReadFile =
    unsafe extern "system" fn(HANDLE, LPVOID, DWORD, *mut DWORD, *mut Overlapped) -> BOOL;
type FnWriteFile =
    unsafe extern "system" fn(HANDLE, LPCVOID, DWORD, *mut DWORD, *mut Overlapped) -> BOOL;
type FnGetOverlappedResult =
    unsafe extern "system" fn(HANDLE, *mut Overlapped, *mut DWORD, BOOL) -> BOOL;
type FnCancelIoEx = unsafe extern "system" fn(HANDLE, *mut Overlapped) -> BOOL;
type FnCreateJobObjectW = unsafe extern "system" fn(*mut SecurityAttributes, LPCWSTR) -> HANDLE;
type FnSetInformationJobObject = unsafe extern "system" fn(HANDLE, i32, LPVOID, DWORD) -> BOOL;
type FnAssignProcessToJobObject = unsafe extern "system" fn(HANDLE, HANDLE) -> BOOL;
type FnResumeThread = unsafe extern "system" fn(HANDLE) -> DWORD;
type FnTerminateProcess = unsafe extern "system" fn(HANDLE, UINT) -> BOOL;
type FnSwitchToThread = unsafe extern "system" fn() -> BOOL;
type FnCreateToolhelp32Snapshot = unsafe extern "system" fn(DWORD, DWORD) -> HANDLE;
type FnProcess32FirstW = unsafe extern "system" fn(HANDLE, *mut ProcessEntry32W) -> BOOL;
type FnProcess32NextW = unsafe extern "system" fn(HANDLE, *mut ProcessEntry32W) -> BOOL;
type FnOpenProcess = unsafe extern "system" fn(DWORD, BOOL, DWORD) -> HANDLE;
type FnConvertSddlW =
    unsafe extern "system" fn(LPCWSTR, DWORD, *mut LPVOID, *mut DWORD) -> BOOL;
type FnCreateProcessAsUserW = unsafe extern "system" fn(
    HANDLE,
    LPCWSTR,
    LPWSTR,
    *mut SecurityAttributes,
    *mut SecurityAttributes,
    BOOL,
    DWORD,
    LPVOID,
    LPCWSTR,
    *mut StartupInfoW,
    *mut ProcessInformation,
) -> BOOL;
type FnOpenProcessToken = unsafe extern "system" fn(HANDLE, DWORD, *mut HANDLE) -> BOOL;
type FnGetTokenInformation =
    unsafe extern "system" fn(HANDLE, DWORD, LPVOID, DWORD, *mut DWORD) -> BOOL;
type FnConvertSidToStringSidW = unsafe extern "system" fn(LPVOID, *mut LPWSTR) -> BOOL;
type FnDuplicateTokenEx = unsafe extern "system" fn(
    HANDLE,
    DWORD,
    *mut SecurityAttributes,
    i32,
    i32,
    *mut HANDLE,
) -> BOOL;
type FnBCryptGenRandom = unsafe extern "system" fn(LPVOID, *mut u8, DWORD, DWORD) -> i32;
type FnRtlGenRandom = unsafe extern "system" fn(*mut u8, DWORD) -> u8;
type FnWtsQueryUserToken = unsafe extern "system" fn(DWORD, *mut HANDLE) -> BOOL;
type FnCreateEnvironmentBlock = unsafe extern "system" fn(*mut LPVOID, HANDLE, BOOL) -> BOOL;
type FnDestroyEnvironmentBlock = unsafe extern "system" fn(LPVOID) -> BOOL;
type FnSetProcessDpiAwarenessContext = unsafe extern "system" fn(isize) -> BOOL;
type FnGetNamedPipeClientProcessId = unsafe extern "system" fn(HANDLE, *mut DWORD) -> BOOL;
type FnGetCurrentProcess = unsafe extern "system" fn() -> HANDLE;
type FnDuplicateHandle =
    unsafe extern "system" fn(HANDLE, HANDLE, HANDLE, *mut HANDLE, DWORD, BOOL, DWORD) -> BOOL;
type FnCreateSharedHandle = unsafe extern "system" fn(
    *mut c_void,
    *const SecurityAttributes,
    DWORD,
    LPCWSTR,
    *mut HANDLE,
) -> HRESULT;
type FnOpenSharedResource1 =
    unsafe extern "system" fn(*mut c_void, HANDLE, REFIID, *mut *mut c_void) -> HRESULT;

#[derive(Clone, Copy)]
struct Win32IpcApi {
    close_handle: FnCloseHandle,
    get_current_process: FnGetCurrentProcess,
    duplicate_handle: FnDuplicateHandle,
    local_free: FnLocalFree,
    get_current_process_id: FnGetCurrentProcessId,
    process_id_to_session_id: FnProcessIdToSessionId,
    create_event_w: FnCreateEventW,
    reset_event: FnResetEvent,
    wait_for_single_object: FnWaitForSingleObject,
    wait_for_multiple_objects: FnWaitForMultipleObjects,
    create_named_pipe_w: FnCreateNamedPipeW,
    connect_named_pipe: FnConnectNamedPipe,
    peek_named_pipe: FnPeekNamedPipe,
    get_named_pipe_client_process_id: Option<FnGetNamedPipeClientProcessId>,
    create_file_w: FnCreateFileW,
    read_file: FnReadFile,
    write_file: FnWriteFile,
    get_overlapped_result: FnGetOverlappedResult,
    cancel_io_ex: FnCancelIoEx,
    create_job_object_w: FnCreateJobObjectW,
    set_information_job_object: FnSetInformationJobObject,
    assign_process_to_job_object: FnAssignProcessToJobObject,
    resume_thread: FnResumeThread,
    terminate_process: FnTerminateProcess,
    switch_to_thread: FnSwitchToThread,
    create_toolhelp32_snapshot: FnCreateToolhelp32Snapshot,
    process32_first_w: FnProcess32FirstW,
    process32_next_w: FnProcess32NextW,
    open_process: FnOpenProcess,
    convert_sddl_w: FnConvertSddlW,
    create_process_as_user_w: FnCreateProcessAsUserW,
    open_process_token: FnOpenProcessToken,
    get_token_information: FnGetTokenInformation,
    convert_sid_to_string_sid_w: FnConvertSidToStringSidW,
    duplicate_token_ex: FnDuplicateTokenEx,
    bcrypt_gen_random: Option<FnBCryptGenRandom>,
    rtl_gen_random: Option<FnRtlGenRandom>,
    wts_query_user_token: Option<FnWtsQueryUserToken>,
    create_environment_block: Option<FnCreateEnvironmentBlock>,
    destroy_environment_block: Option<FnDestroyEnvironmentBlock>,
    set_dpi_awareness_context: Option<FnSetProcessDpiAwarenessContext>,
}

static WIN32_IPC_API: OnceLock<Result<Win32IpcApi, String>> = OnceLock::new();

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn load_system_dll(name: &str) -> Result<HMODULE, String> {
    let wide = to_wide(name);
    let module = LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
    if module.is_null() {
        return Err(format!("LoadLibraryExW({name}) failed: {}", GetLastError()));
    }
    Ok(module)
}

unsafe fn resolve_proc<T: Copy>(module: HMODULE, sym: &[u8]) -> Result<T, String> {
    let ptr = GetProcAddress(module, sym.as_ptr() as *const i8);
    if ptr.is_null() {
        let name = String::from_utf8_lossy(sym.strip_suffix(b"\0").unwrap_or(sym));
        return Err(format!("GetProcAddress({name}) failed: {}", GetLastError()));
    }
    Ok(mem::transmute_copy(&ptr))
}

unsafe fn resolve_proc_opt<T: Copy>(module: HMODULE, sym: &[u8]) -> Option<T> {
    let ptr = GetProcAddress(module, sym.as_ptr() as *const i8);
    if ptr.is_null() {
        None
    } else {
        Some(mem::transmute_copy(&ptr))
    }
}

fn load_ipc_api() -> io::Result<Win32IpcApi> {
    WIN32_IPC_API
        .get_or_init(|| unsafe {
            let k32 = load_system_dll("kernel32.dll")?;
            let adv = load_system_dll("advapi32.dll")?;
            let bcrypt = load_system_dll("bcrypt.dll").ok();
            let wts = load_system_dll("wtsapi32.dll").ok();
            let uenv = load_system_dll("userenv.dll").ok();
            let u32_mod = load_system_dll("user32.dll").ok();

            Ok(Win32IpcApi {
                close_handle: resolve_proc(k32, b"CloseHandle\0")?,
                get_current_process: resolve_proc(k32, b"GetCurrentProcess\0")?,
                duplicate_handle: resolve_proc(k32, b"DuplicateHandle\0")?,
                local_free: resolve_proc(k32, b"LocalFree\0")?,
                get_current_process_id: resolve_proc(k32, b"GetCurrentProcessId\0")?,
                process_id_to_session_id: resolve_proc(k32, b"ProcessIdToSessionId\0")?,
                create_event_w: resolve_proc(k32, b"CreateEventW\0")?,
                reset_event: resolve_proc(k32, b"ResetEvent\0")?,
                wait_for_single_object: resolve_proc(k32, b"WaitForSingleObject\0")?,
                wait_for_multiple_objects: resolve_proc(k32, b"WaitForMultipleObjects\0")?,
                create_named_pipe_w: resolve_proc(k32, b"CreateNamedPipeW\0")?,
                connect_named_pipe: resolve_proc(k32, b"ConnectNamedPipe\0")?,
                peek_named_pipe: resolve_proc(k32, b"PeekNamedPipe\0")?,
                get_named_pipe_client_process_id: resolve_proc_opt(
                    k32,
                    b"GetNamedPipeClientProcessId\0",
                ),
                create_file_w: resolve_proc(k32, b"CreateFileW\0")?,
                read_file: resolve_proc(k32, b"ReadFile\0")?,
                write_file: resolve_proc(k32, b"WriteFile\0")?,
                get_overlapped_result: resolve_proc(k32, b"GetOverlappedResult\0")?,
                cancel_io_ex: resolve_proc(k32, b"CancelIoEx\0")?,
                create_job_object_w: resolve_proc(k32, b"CreateJobObjectW\0")?,
                set_information_job_object: resolve_proc(k32, b"SetInformationJobObject\0")?,
                assign_process_to_job_object: resolve_proc(k32, b"AssignProcessToJobObject\0")?,
                resume_thread: resolve_proc(k32, b"ResumeThread\0")?,
                terminate_process: resolve_proc(k32, b"TerminateProcess\0")?,
                switch_to_thread: resolve_proc(k32, b"SwitchToThread\0")?,
                create_toolhelp32_snapshot: resolve_proc(k32, b"CreateToolhelp32Snapshot\0")?,
                process32_first_w: resolve_proc(k32, b"Process32FirstW\0")?,
                process32_next_w: resolve_proc(k32, b"Process32NextW\0")?,
                open_process: resolve_proc(k32, b"OpenProcess\0")?,
                convert_sddl_w: resolve_proc(
                    adv,
                    b"ConvertStringSecurityDescriptorToSecurityDescriptorW\0",
                )?,
                create_process_as_user_w: resolve_proc(adv, b"CreateProcessAsUserW\0")?,
                open_process_token: resolve_proc(adv, b"OpenProcessToken\0")?,
                get_token_information: resolve_proc(adv, b"GetTokenInformation\0")?,
                convert_sid_to_string_sid_w: resolve_proc(adv, b"ConvertSidToStringSidW\0")?,
                duplicate_token_ex: resolve_proc(adv, b"DuplicateTokenEx\0")?,
                bcrypt_gen_random: bcrypt
                    .and_then(|m| resolve_proc_opt(m, b"BCryptGenRandom\0")),
                rtl_gen_random: resolve_proc_opt(adv, b"SystemFunction036\0"),
                wts_query_user_token: wts
                    .and_then(|m| resolve_proc_opt(m, b"WTSQueryUserToken\0")),
                create_environment_block: uenv
                    .and_then(|m| resolve_proc_opt(m, b"CreateEnvironmentBlock\0")),
                destroy_environment_block: uenv
                    .and_then(|m| resolve_proc_opt(m, b"DestroyEnvironmentBlock\0")),
                set_dpi_awareness_context: u32_mod
                    .and_then(|m| resolve_proc_opt(m, b"SetProcessDpiAwarenessContext\0")),
            })
        })
        .as_ref()
        .copied()
        .map_err(|e| io::Error::new(io::ErrorKind::Unsupported, e.clone()))
}

// --- RAII Guards for Win32 Handles & Buffers ---

struct OwnedHandle {
    handle: HANDLE,
    close: FnCloseHandle,
}

unsafe impl Send for OwnedHandle {}

impl OwnedHandle {
    fn new(handle: HANDLE, close: FnCloseHandle) -> Option<Self> {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(Self { handle, close })
        }
    }

    fn raw(&self) -> HANDLE {
        self.handle
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
            unsafe { (self.close)(self.handle) };
            self.handle = ptr::null_mut();
        }
    }
}

struct LocalMem {
    ptr: LPVOID,
    free: FnLocalFree,
}

impl Drop for LocalMem {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.free)(self.ptr) };
            self.ptr = ptr::null_mut();
        }
    }
}

struct EnvBlock {
    ptr: LPVOID,
    destroy: FnDestroyEnvironmentBlock,
}

impl Drop for EnvBlock {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.destroy)(self.ptr) };
            self.ptr = ptr::null_mut();
        }
    }
}

// --- Overlapped Named Pipe I/O Helpers ---

unsafe fn create_manual_event(api: &Win32IpcApi) -> io::Result<OwnedHandle> {
    let h = (api.create_event_w)(ptr::null_mut(), TRUE, FALSE, ptr::null());
    OwnedHandle::new(h, api.close_handle)
        .ok_or_else(|| io::Error::new(io::ErrorKind::Other, format!("CreateEventW: {}", GetLastError())))
}

/// Cancels a pending overlapped I/O and waits for the kernel to release `ov`
/// so the stack-allocated `Overlapped` is never touched after returning.
unsafe fn cancel_overlapped_safely(
    api: &Win32IpcApi,
    pipe: HANDLE,
    ov: &mut Overlapped,
) -> (bool, DWORD) {
    let _ = (api.cancel_io_ex)(pipe, ov);
    let mut transferred: DWORD = 0;
    let ok = (api.get_overlapped_result)(pipe, ov, &mut transferred, TRUE) != FALSE;
    (ok, transferred)
}

unsafe fn pipe_read_exact(
    api: &Win32IpcApi,
    pipe: HANDLE,
    event: HANDLE,
    buf: &mut [u8],
    timeout_ms: u32,
) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
    let mut read_total = 0usize;
    while read_total < buf.len() {
        let _ = (api.reset_event)(event);
        let mut ov: Overlapped = mem::zeroed();
        ov.h_event = event;
        let mut n: DWORD = 0;
        let ok = (api.read_file)(
            pipe,
            buf[read_total..].as_mut_ptr() as LPVOID,
            (buf.len() - read_total) as DWORD,
            &mut n,
            &mut ov,
        );
        if ok == FALSE {
            let err = GetLastError();
            if err == ERROR_IO_PENDING {
                let rem = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(u32::MAX as u128) as DWORD;
                let w = (api.wait_for_single_object)(event, rem);
                if w != WAIT_OBJECT_0 {
                    let (completed, transferred) = cancel_overlapped_safely(api, pipe, &mut ov);
                    if completed {
                        if transferred == 0 {
                            return Err(io::Error::new(
                                io::ErrorKind::ConnectionReset,
                                "WGC helper pipe EOF",
                            ));
                        }
                        read_total += transferred as usize;
                        continue;
                    }
                    if read_total == 0 && w == WAIT_TIMEOUT {
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        "WGC helper pipe read timed out mid-frame",
                    ));
                }
                if (api.get_overlapped_result)(pipe, &mut ov, &mut n, FALSE) == FALSE {
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        format!("WGC pipe GetOverlappedResult(read): {}", GetLastError()),
                    ));
                }
            } else if err == ERROR_BROKEN_PIPE {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "WGC helper pipe closed",
                ));
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    format!("WGC pipe ReadFile failed: {err}"),
                ));
            }
        }
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "WGC helper pipe EOF",
            ));
        }
        read_total += n as usize;
    }
    Ok(())
}

unsafe fn pipe_write_all(
    api: &Win32IpcApi,
    pipe: HANDLE,
    event: HANDLE,
    buf: &[u8],
    timeout_ms: u32,
) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
    let mut written_total = 0usize;
    while written_total < buf.len() {
        let _ = (api.reset_event)(event);
        let mut ov: Overlapped = mem::zeroed();
        ov.h_event = event;
        let mut n: DWORD = 0;
        let ok = (api.write_file)(
            pipe,
            buf[written_total..].as_ptr() as LPCVOID,
            (buf.len() - written_total) as DWORD,
            &mut n,
            &mut ov,
        );
        if ok == FALSE {
            let err = GetLastError();
            if err == ERROR_IO_PENDING {
                let rem = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(u32::MAX as u128) as DWORD;
                let w = (api.wait_for_single_object)(event, rem);
                if w != WAIT_OBJECT_0 {
                    let (completed, transferred) = cancel_overlapped_safely(api, pipe, &mut ov);
                    if completed {
                        if transferred == 0 {
                            return Err(io::Error::new(
                                io::ErrorKind::ConnectionReset,
                                "WGC helper pipe write returned 0 bytes",
                            ));
                        }
                        written_total += transferred as usize;
                        continue;
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "WGC helper pipe write timed out",
                    ));
                }
                if (api.get_overlapped_result)(pipe, &mut ov, &mut n, FALSE) == FALSE {
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        format!("WGC pipe GetOverlappedResult(write): {}", GetLastError()),
                    ));
                }
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    format!("WGC pipe WriteFile failed: {err}"),
                ));
            }
        }
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "WGC helper pipe write returned 0 bytes",
            ));
        }
        written_total += n as usize;
    }
    Ok(())
}

unsafe fn pipe_available_bytes(api: &Win32IpcApi, pipe: HANDLE) -> io::Result<u32> {
    let mut avail: DWORD = 0;
    let ok = (api.peek_named_pipe)(
        pipe,
        ptr::null_mut(),
        0,
        ptr::null_mut(),
        &mut avail,
        ptr::null_mut(),
    );
    if ok == FALSE {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionReset,
            format!("PeekNamedPipe failed: {}", GetLastError()),
        ));
    }
    Ok(avail)
}

// --- Binary Wire Packet Encoding/Decoding ---

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReadyMsg {
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    handle0: u64,
    handle1: u64,
    flags: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameMsg {
    slot: u8,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
}

fn encode_ready(msg: &ReadyMsg) -> [u8; 1 + READY_PAYLOAD_LEN] {
    let mut out = [0u8; 1 + READY_PAYLOAD_LEN];
    out[0] = MSG_READY;
    out[4..8].copy_from_slice(&msg.width.to_le_bytes());
    out[8..12].copy_from_slice(&msg.height.to_le_bytes());
    out[12..16].copy_from_slice(&msg.format.to_le_bytes());
    out[16..24].copy_from_slice(&msg.handle0.to_le_bytes());
    out[24..32].copy_from_slice(&msg.handle1.to_le_bytes());
    out[32..36].copy_from_slice(&msg.flags.to_le_bytes());
    out
}

fn decode_ready_payload(payload: &[u8; READY_PAYLOAD_LEN]) -> ReadyMsg {
    ReadyMsg {
        width: u32::from_le_bytes([payload[3], payload[4], payload[5], payload[6]]),
        height: u32::from_le_bytes([payload[7], payload[8], payload[9], payload[10]]),
        format: u32::from_le_bytes([payload[11], payload[12], payload[13], payload[14]]),
        handle0: u64::from_le_bytes([
            payload[15],
            payload[16],
            payload[17],
            payload[18],
            payload[19],
            payload[20],
            payload[21],
            payload[22],
        ]),
        handle1: u64::from_le_bytes([
            payload[23],
            payload[24],
            payload[25],
            payload[26],
            payload[27],
            payload[28],
            payload[29],
            payload[30],
        ]),
        flags: u32::from_le_bytes([payload[31], payload[32], payload[33], payload[34]]),
    }
}

fn encode_frame(msg: &FrameMsg) -> [u8; 1 + FRAME_PAYLOAD_LEN] {
    let mut out = [0u8; 1 + FRAME_PAYLOAD_LEN];
    out[0] = MSG_FRAME;
    out[1] = msg.slot;
    out[4..8].copy_from_slice(&msg.width.to_le_bytes());
    out[8..12].copy_from_slice(&msg.height.to_le_bytes());
    out[12..16].copy_from_slice(&msg.format.to_le_bytes());
    out
}

fn decode_frame_payload(payload: &[u8; FRAME_PAYLOAD_LEN]) -> FrameMsg {
    FrameMsg {
        slot: payload[0],
        width: u32::from_le_bytes([payload[3], payload[4], payload[5], payload[6]]),
        height: u32::from_le_bytes([payload[7], payload[8], payload[9], payload[10]]),
        format: u32::from_le_bytes([payload[11], payload[12], payload[13], payload[14]]),
    }
}

fn encode_err(hr: i32, text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes();
    if bytes.len() > MAX_ERR_MSG_LEN {
        bytes = &bytes[..MAX_ERR_MSG_LEN];
    }
    let len = bytes.len() as u16;
    let mut out = Vec::with_capacity(7 + bytes.len());
    out.push(MSG_ERR);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&hr.to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

// --- Cross-Device D3D11_QUERY_EVENT Fence ---

unsafe fn create_event_query(device: *mut ID3D11Device) -> io::Result<ComPtr<ID3D11Query>> {
    let desc = D3D11_QUERY_DESC {
        Query: D3D11_QUERY_EVENT,
        MiscFlags: 0,
    };
    let mut query: *mut ID3D11Query = ptr::null_mut();
    let hr = (*device).CreateQuery(&desc, &mut query);
    if hr != S_OK || query.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("CreateQuery(D3D11_QUERY_EVENT) failed: {hr:#x}"),
        ));
    }
    Ok(ComPtr(query))
}

/// Ensures GPU work submitted on `context` has finished before handing a
/// `D3D11_RESOURCE_MISC_SHARED` slot across independent D3D11 devices
/// (critical on AMD and Intel WDDM drivers where `Flush()` alone does not fence).
unsafe fn gpu_fence_wait(
    api: &Win32IpcApi,
    device: *mut ID3D11Device,
    context: *mut ID3D11DeviceContext,
    query: *mut ID3D11Query,
) -> io::Result<()> {
    let async_obj = query as *mut ID3D11Asynchronous;
    (*context).End(async_obj);
    (*context).Flush();
    let start = Instant::now();
    let spin_until = start + Duration::from_millis(2);
    let deadline = start + Duration::from_millis(GPU_FENCE_TIMEOUT_MS);
    let mut done: BOOL = FALSE;
    loop {
        let hr = (*context).GetData(
            async_obj,
            &mut done as *mut BOOL as *mut c_void,
            mem::size_of::<BOOL>() as UINT,
            0,
        );
        if hr == S_OK && done != FALSE {
            return Ok(());
        }
        if hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET {
            let removed = (*device).GetDeviceRemovedReason();
            log::warn!("WGC IPC GPU fence detected device lost: hr={hr:#x}, removed={removed:#x}");
            return Err(io::ErrorKind::ConnectionReset.into());
        }
        if hr != S_FALSE_HR && hr != S_OK {
            let removed = (*device).GetDeviceRemovedReason();
            log::warn!("WGC IPC GPU fence GetData failed: hr={hr:#x}, removed={removed:#x}");
            return Err(io::ErrorKind::ConnectionReset.into());
        }
        let now = Instant::now();
        if now >= deadline {
            let removed = (*device).GetDeviceRemovedReason();
            log::warn!(
                "WGC IPC GPU fence timed out after {}ms (removed={removed:#x})",
                GPU_FENCE_TIMEOUT_MS
            );
            return Err(io::ErrorKind::ConnectionReset.into());
        }
        if now < spin_until {
            let _ = (api.switch_to_thread)();
        } else {
            thread::sleep(Duration::from_millis(1));
        }
    }
}

unsafe fn get_token_user_sid(api: &Win32IpcApi, token: HANDLE) -> io::Result<String> {
    let mut needed: DWORD = 0;
    let _ = (api.get_token_information)(token, TOKEN_USER_CLASS, ptr::null_mut(), 0, &mut needed);
    let err = GetLastError();
    if needed == 0 || (err != ERROR_INSUFFICIENT_BUFFER && err != 0) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("GetTokenInformation(TokenUser, size) failed: {err}"),
        ));
    }
    if (needed as usize) < mem::size_of::<TokenUser>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("GetTokenInformation(TokenUser) returned undersized buffer: {needed}"),
        ));
    }
    let word_len = (needed as usize + mem::size_of::<usize>() - 1) / mem::size_of::<usize>();
    let mut buf = vec![0usize; word_len];
    if (api.get_token_information)(
        token,
        TOKEN_USER_CLASS,
        buf.as_mut_ptr() as LPVOID,
        needed,
        &mut needed,
    ) == FALSE
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("GetTokenInformation(TokenUser) failed: {}", GetLastError()),
        ));
    }
    if (needed as usize) < mem::size_of::<TokenUser>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("GetTokenInformation(TokenUser) wrote undersized data: {needed}"),
        ));
    }
    let token_user = &*(buf.as_ptr() as *const TokenUser);
    if token_user.user.sid.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "TokenUser SID pointer was null",
        ));
    }
    let mut sid_w: LPWSTR = ptr::null_mut();
    if (api.convert_sid_to_string_sid_w)(token_user.user.sid, &mut sid_w) == FALSE
        || sid_w.is_null()
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("ConvertSidToStringSidW failed: {}", GetLastError()),
        ));
    }
    let _sid_guard = LocalMem {
        ptr: sid_w as LPVOID,
        free: api.local_free,
    };
    let mut len = 0usize;
    while len < 256 && *sid_w.add(len) != 0 {
        len += 1;
    }
    Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
        sid_w, len,
    )))
}

/// Returns `true` only when the current process token belongs to `NT AUTHORITY\SYSTEM`
/// (`S-1-5-18`). Non-SYSTEM interactive processes must not spawn `--wgc-helper`.
pub fn is_current_process_system() -> bool {
    let api = match load_ipc_api() {
        Ok(a) => a,
        Err(_) => return false,
    };
    unsafe {
        let mut token_raw: HANDLE = ptr::null_mut();
        if (api.open_process_token)((api.get_current_process)(), TOKEN_QUERY, &mut token_raw)
            == FALSE
        {
            return false;
        }
        let token = match OwnedHandle::new(token_raw, api.close_handle) {
            Some(t) => t,
            None => return false,
        };
        match get_token_user_sid(&api, token.raw()) {
            Ok(sid) => sid.eq_ignore_ascii_case(LOCAL_SYSTEM_SID),
            Err(_) => false,
        }
    }
}

fn build_pipe_sddl(user_sid: &str) -> io::Result<String> {
    let valid = user_sid.len() <= 128
        && user_sid.strip_prefix("S-1-").map_or(false, |rest| {
            let mut count = 0usize;
            for seg in rest.split('-') {
                if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
                    return false;
                }
                count += 1;
            }
            count >= 2
        });
    if !valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Refusing invalid user SID for WGC pipe SDDL: {user_sid}"),
        ));
    }
    Ok(format!("D:(A;;GA;;;SY)(A;;GRGW;;;{user_sid})"))
}

unsafe fn generate_random_hex_128(api: &Win32IpcApi) -> io::Result<String> {
    let mut bytes = [0u8; 16];
    let ok = if let Some(bcrypt_rng) = api.bcrypt_gen_random {
        bcrypt_rng(
            ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as DWORD,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        ) == 0
    } else if let Some(rtl_rng) = api.rtl_gen_random {
        rtl_rng(bytes.as_mut_ptr(), bytes.len() as DWORD) != 0
    } else {
        false
    };
    if !ok {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            "CSPRNG unavailable for WGC named pipe suffix",
        ));
    }
    let mut hex = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

// --- User-Session Token Discovery & Safe Process Launch ---

unsafe fn acquire_session_user_token(
    api: &Win32IpcApi,
    session_id: DWORD,
) -> io::Result<OwnedHandle> {
    if let Some(wts_query) = api.wts_query_user_token {
        let mut token: HANDLE = ptr::null_mut();
        if wts_query(session_id, &mut token) != FALSE {
            if let Some(owned) = OwnedHandle::new(token, api.close_handle) {
                return Ok(owned);
            }
        } else {
            let err = GetLastError();
            if err == ERROR_NO_TOKEN {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("No logged-on user in session {session_id} (ERROR_NO_TOKEN)"),
                ));
            }
        }
    }

    // Fallback when SeTcbPrivilege is absent: duplicate explorer.exe's primary
    // token inside the exact same session.
    let snap_raw = (api.create_toolhelp32_snapshot)(TH32CS_SNAPPROCESS, 0);
    let snap = OwnedHandle::new(snap_raw, api.close_handle).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Other,
            format!("CreateToolhelp32Snapshot failed: {}", GetLastError()),
        )
    })?;

    let mut entry: ProcessEntry32W = mem::zeroed();
    entry.dw_size = mem::size_of::<ProcessEntry32W>() as DWORD;
    if (api.process32_first_w)(snap.raw(), &mut entry) == FALSE {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "No interactive user shell found in session",
        ));
    }

    let mut explorer_pid: DWORD = 0;
    loop {
        let len = entry
            .sz_exe_file
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.sz_exe_file.len());
        let name = String::from_utf16_lossy(&entry.sz_exe_file[..len]);
        if name.eq_ignore_ascii_case("explorer.exe") {
            let mut proc_session: DWORD = 0;
            if (api.process_id_to_session_id)(entry.th32_process_id, &mut proc_session) != FALSE
                && proc_session == session_id
            {
                explorer_pid = entry.th32_process_id;
                break;
            }
        }
        if (api.process32_next_w)(snap.raw(), &mut entry) == FALSE {
            break;
        }
    }

    if explorer_pid == 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("No explorer.exe in session {session_id}"),
        ));
    }

    let proc_h = OwnedHandle::new(
        (api.open_process)(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, explorer_pid),
        api.close_handle,
    )
    .ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("OpenProcess(explorer={explorer_pid}) failed: {}", GetLastError()),
        )
    })?;

    let mut raw_tok: HANDLE = ptr::null_mut();
    if (api.open_process_token)(
        proc_h.raw(),
        TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY,
        &mut raw_tok,
    ) == FALSE
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("OpenProcessToken(explorer) failed: {}", GetLastError()),
        ));
    }
    let src_tok = OwnedHandle::new(raw_tok, api.close_handle).ok_or_else(|| {
        io::Error::new(io::ErrorKind::Other, "OpenProcessToken returned null")
    })?;

    let mut dup_tok: HANDLE = ptr::null_mut();
    if (api.duplicate_token_ex)(
        src_tok.raw(),
        MAXIMUM_ALLOWED,
        ptr::null_mut(),
        SECURITY_IMPERSONATION,
        TOKEN_PRIMARY,
        &mut dup_tok,
    ) == FALSE
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("DuplicateTokenEx(explorer) failed: {}", GetLastError()),
        ));
    }
    OwnedHandle::new(dup_tok, api.close_handle)
        .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "DuplicateTokenEx returned null"))
}

unsafe fn create_kill_on_close_job(api: &Win32IpcApi) -> io::Result<OwnedHandle> {
    let raw = (api.create_job_object_w)(ptr::null_mut(), ptr::null());
    let job = OwnedHandle::new(raw, api.close_handle).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Other,
            format!("CreateJobObjectW failed: {}", GetLastError()),
        )
    })?;
    let mut info: JobObjectExtendedLimitInformation = mem::zeroed();
    info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let ok = (api.set_information_job_object)(
        job.raw(),
        JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
        &mut info as *mut _ as LPVOID,
        mem::size_of::<JobObjectExtendedLimitInformation>() as DWORD,
    );
    if ok == FALSE {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("SetInformationJobObject failed: {}", GetLastError()),
        ));
    }
    Ok(job)
}

unsafe fn create_hardened_pipe(
    api: &Win32IpcApi,
    pipe_name: &str,
    sddl: &str,
) -> io::Result<OwnedHandle> {
    let sddl_w = to_wide(sddl);
    let mut sd: LPVOID = ptr::null_mut();
    if (api.convert_sddl_w)(sddl_w.as_ptr(), SDDL_REVISION_1, &mut sd, ptr::null_mut()) == FALSE
        || sd.is_null()
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {}",
                GetLastError()
            ),
        ));
    }
    let _sd_guard = LocalMem {
        ptr: sd,
        free: api.local_free,
    };

    let mut sa = SecurityAttributes {
        n_length: mem::size_of::<SecurityAttributes>() as DWORD,
        lp_security_descriptor: sd,
        b_inherit_handle: FALSE,
    };
    let name_w = to_wide(pipe_name);
    let raw = (api.create_named_pipe_w)(
        name_w.as_ptr(),
        PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
        1,
        4096,
        4096,
        0,
        &mut sa,
    );
    OwnedHandle::new(raw, api.close_handle).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Other,
            format!("CreateNamedPipeW({pipe_name}) failed: {}", GetLastError()),
        )
    })
}

fn quote_win_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

unsafe fn spawn_user_helper(
    api: &Win32IpcApi,
    user_token: &OwnedHandle,
    pipe_name: &str,
    luid_low: u32,
    luid_high: i32,
    device_name: &str,
    width: u32,
    height: u32,
    allow_hdr: bool,
) -> io::Result<(OwnedHandle, OwnedHandle, DWORD)> {
    let job = create_kill_on_close_job(api)?;

    let exe_path = env::current_exe().map_err(|e| {
        io::Error::new(io::ErrorKind::Other, format!("current_exe failed: {e}"))
    })?;
    let exe_str = exe_path.to_string_lossy();
    let exe_w = to_wide(&exe_str);
    let work_dir_w = exe_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| to_wide(&p.to_string_lossy()));
    let hdr_flag = if allow_hdr { 1u8 } else { 0u8 };
    let cmd_str = format!(
        "{} {HELPER_FLAG} {} {luid_low} {luid_high} {} {width} {height} {hdr_flag}",
        quote_win_arg(&exe_str),
        quote_win_arg(pipe_name),
        quote_win_arg(device_name),
    );
    let mut cmd_w = to_wide(&cmd_str);
    let mut desktop_w = to_wide("winsta0\\default");

    let mut env_guard: Option<EnvBlock> = None;
    let mut creation_flags = CREATE_NO_WINDOW | CREATE_SUSPENDED;
    let mut env_ptr: LPVOID = ptr::null_mut();
    if let (Some(create_env), Some(destroy_env)) =
        (api.create_environment_block, api.destroy_environment_block)
    {
        if create_env(&mut env_ptr, user_token.raw(), FALSE) != FALSE && !env_ptr.is_null() {
            creation_flags |= CREATE_UNICODE_ENVIRONMENT;
            env_guard = Some(EnvBlock {
                ptr: env_ptr,
                destroy: destroy_env,
            });
        } else {
            log::warn!(
                "CreateEnvironmentBlock failed (err={}); spawning WGC helper without user environment block",
                GetLastError()
            );
            env_ptr = ptr::null_mut();
        }
    } else {
        log::warn!("CreateEnvironmentBlock unavailable; spawning WGC helper without user environment block");
    }

    let mut si: StartupInfoW = mem::zeroed();
    si.cb = mem::size_of::<StartupInfoW>() as DWORD;
    si.lp_desktop = desktop_w.as_mut_ptr();
    si.dw_flags = STARTF_USESHOWWINDOW;
    si.w_show_window = SW_HIDE;

    let mut pi: ProcessInformation = mem::zeroed();
    let ok = (api.create_process_as_user_w)(
        user_token.raw(),
        exe_w.as_ptr(),
        cmd_w.as_mut_ptr(),
        ptr::null_mut(),
        ptr::null_mut(),
        FALSE,
        creation_flags,
        env_ptr,
        work_dir_w.as_ref().map_or(ptr::null(), |v| v.as_ptr()),
        &mut si,
        &mut pi,
    );
    drop(env_guard);

    if ok == FALSE {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("CreateProcessAsUserW(--wgc-helper) failed: {}", GetLastError()),
        ));
    }

    let proc_handle = OwnedHandle::new(pi.h_process, api.close_handle).ok_or_else(|| {
        io::Error::new(io::ErrorKind::Other, "CreateProcessAsUserW returned null hProcess")
    })?;
    let thread_handle = OwnedHandle::new(pi.h_thread, api.close_handle).ok_or_else(|| {
        io::Error::new(io::ErrorKind::Other, "CreateProcessAsUserW returned null hThread")
    })?;

    if (api.assign_process_to_job_object)(job.raw(), proc_handle.raw()) == FALSE {
        let err = GetLastError();
        let _ = (api.terminate_process)(proc_handle.raw(), 1);
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("AssignProcessToJobObject failed: {err}"),
        ));
    }

    if (api.resume_thread)(thread_handle.raw()) == u32::MAX {
        let err = GetLastError();
        let _ = (api.terminate_process)(proc_handle.raw(), 1);
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("ResumeThread(--wgc-helper) failed: {err}"),
        ));
    }

    Ok((proc_handle, job, pi.dw_process_id))
}

// --- Parent Side: WgcIpcCapturer (runs inside SYSTEM `--server`) ---

pub struct WgcIpcCapturer {
    api: Win32IpcApi,
    output_textures: [ComPtr<ID3D11Texture2D>; 2],
    output_slot: usize,
    shared_textures: [ComPtr<ID3D11Texture2D>; 2],
    event_query: ComPtr<ID3D11Query>,
    context: ComPtr<ID3D11DeviceContext>,
    device: ComPtr<ID3D11Device>,
    output_desc: D3D11_TEXTURE2D_DESC,
    pipe: Option<OwnedHandle>,
    read_event: OwnedHandle,
    write_event: OwnedHandle,
    child_process: OwnedHandle,
    _job: OwnedHandle,
    luid: (u32, i32),
    device_name: String,
    expected_width: u32,
    expected_height: u32,
    received_first_frame: bool,
}

impl WgcIpcCapturer {
    pub fn new(
        device: *mut ID3D11Device,
        context: *mut ID3D11DeviceContext,
        luid: (u32, i32),
        device_name: &str,
        width: u32,
        height: u32,
        allow_hdr: bool,
    ) -> io::Result<Self> {
        if device.is_null()
            || context.is_null()
            || width == 0
            || height == 0
            || device_name.trim().is_empty()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "WgcIpcCapturer requires valid D3D11 device, context, non-blank name, and non-zero size",
            ));
        }
        if !wgc::is_default_interactive_desktop() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "WGC helper skipped on non-Default desktop",
            ));
        }

        let api = load_ipc_api()?;
        unsafe {
            let pid = (api.get_current_process_id)();
            let mut session_id: DWORD = 0;
            if (api.process_id_to_session_id)(pid, &mut session_id) == FALSE || session_id == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("WGC helper unavailable in session {session_id}"),
                ));
            }

            let user_token = acquire_session_user_token(&api, session_id)?;
            let user_sid = get_token_user_sid(&api, user_token.raw())?;
            let pipe_sddl = build_pipe_sddl(&user_sid)?;
            let rand_suffix = generate_random_hex_128(&api)?;
            let seq = PIPE_SEQ.fetch_add(1, Ordering::Relaxed);
            let pipe_name = format!("\\\\.\\pipe\\rustdesk_wgc_{pid}_{seq}_{rand_suffix}");
            let pipe = create_hardened_pipe(&api, &pipe_name, &pipe_sddl)?;
            let read_event = create_manual_event(&api)?;
            let write_event = create_manual_event(&api)?;

            let mut connect_ov: Overlapped = mem::zeroed();
            connect_ov.h_event = read_event.raw();
            let connected_immediately =
                if (api.connect_named_pipe)(pipe.raw(), &mut connect_ov) != FALSE {
                    true
                } else {
                    let err = GetLastError();
                    if err == ERROR_PIPE_CONNECTED {
                        true
                    } else if err == ERROR_IO_PENDING {
                        false
                    } else {
                        return Err(io::Error::new(
                            io::ErrorKind::Other,
                            format!("ConnectNamedPipe failed: {err}"),
                        ));
                    }
                };

            let (child_process, job, child_pid) = match spawn_user_helper(
                &api,
                &user_token,
                &pipe_name,
                luid.0,
                luid.1,
                device_name,
                width,
                height,
                allow_hdr,
            ) {
                Ok(triple) => triple,
                Err(e) => {
                    if !connected_immediately {
                        let _ = cancel_overlapped_safely(&api, pipe.raw(), &mut connect_ov);
                    }
                    return Err(e);
                }
            };

            if !connected_immediately {
                let handles = [read_event.raw(), child_process.raw()];
                let w = (api.wait_for_multiple_objects)(
                    2,
                    handles.as_ptr(),
                    FALSE,
                    HELPER_CONNECT_TIMEOUT_MS as DWORD,
                );
                if w != WAIT_OBJECT_0 {
                    let _ = cancel_overlapped_safely(&api, pipe.raw(), &mut connect_ov);
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        if w == WAIT_OBJECT_0 + 1 {
                            "WGC helper exited before connecting to pipe"
                        } else {
                            "Timed out waiting for WGC helper to connect"
                        },
                    ));
                }
                let mut dummy: DWORD = 0;
                if (api.get_overlapped_result)(pipe.raw(), &mut connect_ov, &mut dummy, FALSE)
                    == FALSE
                {
                    return Err(io::Error::new(
                        io::ErrorKind::Other,
                        format!("ConnectNamedPipe completion failed: {}", GetLastError()),
                    ));
                }
            }

            if let Some(get_client_pid) = api.get_named_pipe_client_process_id {
                let mut client_pid: DWORD = 0;
                if get_client_pid(pipe.raw(), &mut client_pid) == FALSE || client_pid != child_pid {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!(
                            "Unexpected WGC pipe client PID {client_pid} (expected {child_pid})"
                        ),
                    ));
                }
            }

            // Read initial READY or ERR packet from helper.
            let mut tag = [0u8; 1];
            pipe_read_exact(
                &api,
                pipe.raw(),
                read_event.raw(),
                &mut tag,
                HELPER_CONNECT_TIMEOUT_MS as u32,
            )?;
            let ready = match tag[0] {
                MSG_READY => {
                    let mut payload = [0u8; READY_PAYLOAD_LEN];
                    pipe_read_exact(
                        &api,
                        pipe.raw(),
                        read_event.raw(),
                        &mut payload,
                        HELPER_CONNECT_TIMEOUT_MS as u32,
                    )?;
                    decode_ready_payload(&payload)
                }
                MSG_ERR => {
                    let mut hdr = [0u8; 6];
                    pipe_read_exact(&api, pipe.raw(), read_event.raw(), &mut hdr, 1000)?;
                    let len = (u16::from_le_bytes([hdr[0], hdr[1]]) as usize).min(MAX_ERR_MSG_LEN);
                    let hr = i32::from_le_bytes([hdr[2], hdr[3], hdr[4], hdr[5]]);
                    let mut msg_buf = vec![0u8; len];
                    if len > 0 {
                        let _ = pipe_read_exact(&api, pipe.raw(), read_event.raw(), &mut msg_buf, 1000);
                    }
                    let msg = String::from_utf8_lossy(&msg_buf);
                    return Err(io::Error::new(
                        io::ErrorKind::Other,
                        format!("WGC helper init error (hr={hr:#x}): {msg}"),
                    ));
                }
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("Unexpected WGC helper handshake tag: {other}"),
                    ));
                }
            };

            if ready.width != width
                || ready.height != height
                || ready.handle0 == 0
                || ready.handle1 == 0
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "WGC helper READY mismatch: got {}x{} (expected {}x{}), handles={:#x}/{:#x}",
                        ready.width, ready.height, width, height, ready.handle0, ready.handle1
                    ),
                ));
            }

            let is_nt_handle = (ready.flags & READY_FLAG_NTHANDLE) != 0;
            let (shared0, shared1) = if is_nt_handle {
                let mut dev1_ptr: *mut c_void = ptr::null_mut();
                let hr_dev1 = (*device).QueryInterface(&IID_ID3D11_DEVICE1, &mut dev1_ptr);
                if hr_dev1 != S_OK || dev1_ptr.is_null() {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        format!("QI(ID3D11Device1) failed: {hr_dev1:#x}"),
                    ));
                }
                let dev1 = ComPtr(dev1_ptr as *mut IUnknown);
                let s0 = open_nt_shared_texture(
                    &api,
                    dev1.0,
                    child_process.raw(),
                    ready.handle0,
                    luid,
                    0,
                )?;
                let s1 = open_nt_shared_texture(
                    &api,
                    dev1.0,
                    child_process.raw(),
                    ready.handle1,
                    luid,
                    1,
                )?;
                let opened_pkt = [CMD_HANDLES_OPENED, 0, 0, 0];
                pipe_write_all(&api, pipe.raw(), write_event.raw(), &opened_pkt, 1000)?;
                (s0, s1)
            } else {
                let s0 = open_kmt_shared_texture(device, ready.handle0, luid, 0)?;
                let s1 = open_kmt_shared_texture(device, ready.handle1, luid, 1)?;
                (s0, s1)
            };

            let mut out_desc = D3D11_TEXTURE2D_DESC {
                Width: ready.width,
                Height: ready.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: ready.format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET,
                CPUAccessFlags: 0,
                MiscFlags: D3D11_RESOURCE_MISC_SHARED,
            };
            let mut output_textures: [ComPtr<ID3D11Texture2D>; 2] =
                [ComPtr(ptr::null_mut()), ComPtr(ptr::null_mut())];
            for slot in output_textures.iter_mut() {
                let mut out_tex: *mut ID3D11Texture2D = ptr::null_mut();
                let mut hr_out = (*device).CreateTexture2D(&out_desc, ptr::null(), &mut out_tex);
                if hr_out != S_OK || out_tex.is_null() {
                    out_desc.MiscFlags = 0;
                    out_tex = ptr::null_mut();
                    hr_out = (*device).CreateTexture2D(&out_desc, ptr::null(), &mut out_tex);
                }
                if hr_out != S_OK || out_tex.is_null() {
                    return Err(io::Error::new(
                        io::ErrorKind::Other,
                        format!("WGC IPC output CreateTexture2D failed: {hr_out:#x}"),
                    ));
                }
                *slot = ComPtr(out_tex);
            }
            let event_query = create_event_query(device)?;

            (*device).AddRef();
            (*context).AddRef();

            log::info!(
                "WGC user-session helper active on {} ({}x{}, fmt={}, session={}, share={})",
                device_name,
                ready.width,
                ready.height,
                ready.format,
                session_id,
                if is_nt_handle { "nt-0x802" } else { "kmt-0x2" },
            );

            Ok(Self {
                api,
                device: ComPtr(device),
                context: ComPtr(context),
                event_query,
                shared_textures: [shared0, shared1],
                output_textures,
                output_slot: 0,
                output_desc: out_desc,
                pipe: Some(pipe),
                read_event,
                write_event,
                child_process,
                _job: job,
                luid,
                device_name: device_name.to_string(),
                expected_width: width,
                expected_height: height,
                received_first_frame: false,
            })
        }
    }

    pub fn fallback_to_sdr(&mut self) -> io::Result<()> {
        if self.output_desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM {
            return Ok(());
        }
        let replacement = Self::new(
            self.device.0,
            self.context.0,
            self.luid,
            &self.device_name,
            self.expected_width,
            self.expected_height,
            false,
        )?;
        *self = replacement;
        Ok(())
    }

    fn poison_pipe(&mut self) -> io::Error {
        self.pipe = None;
        io::ErrorKind::ConnectionReset.into()
    }

    /// Lightweight non-blocking liveness probe that never waits, copies pixels,
    /// or consumes queued IPC frames.
    pub fn probe_health(&mut self) -> io::Result<()> {
        unsafe {
            let removed_hr = (*self.device.0).GetDeviceRemovedReason();
            if removed_hr != S_OK {
                log::warn!("WGC IPC D3D11 device removed: hr={removed_hr:#x}");
                return Err(self.poison_pipe());
            }
            let pipe = match self.pipe.as_ref() {
                Some(p) => p.raw(),
                None => return Err(io::ErrorKind::ConnectionReset.into()),
            };
            if (self.api.wait_for_single_object)(self.child_process.raw(), 0) != WAIT_TIMEOUT {
                log::info!("WGC IPC helper process exited during health probe");
                return Err(self.poison_pipe());
            }
            if pipe_available_bytes(&self.api, pipe).is_err() {
                return Err(self.poison_pipe());
            }
        }
        Ok(())
    }

    pub fn acquire_texture(
        &mut self,
        timeout_ms: UINT,
    ) -> io::Result<(*mut ID3D11Texture2D, D3D11_TEXTURE2D_DESC)> {
        unsafe {
            let removed_hr = (*self.device.0).GetDeviceRemovedReason();
            if removed_hr != S_OK {
                log::warn!("WGC IPC D3D11 device removed: hr={removed_hr:#x}");
                return Err(self.poison_pipe());
            }
        }
        let pipe = match self.pipe.as_ref() {
            Some(p) => p.raw(),
            None => return Err(io::ErrorKind::ConnectionReset.into()),
        };

        let effective_timeout = if self.received_first_frame {
            timeout_ms.max(1)
        } else {
            (timeout_ms as u64).max(FIRST_FRAME_MIN_WAIT_MS) as UINT
        };

        unsafe {
            let mut latest = self.read_one_frame_msg(pipe, effective_timeout)?;

            // Drain any newer queued frames immediately so latency stays minimal.
            loop {
                let avail = match pipe_available_bytes(&self.api, pipe) {
                    Ok(a) => a,
                    Err(_) => return Err(self.poison_pipe()),
                };
                if avail < (1 + FRAME_PAYLOAD_LEN) as u32 {
                    break;
                }
                let prev_slot = latest.slot;
                match self.read_one_frame_msg(pipe, 50) {
                    Ok(newer) => {
                        self.send_ack(pipe, prev_slot)?;
                        latest = newer;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e),
                }
            }

            let slot = latest.slot as usize;
            if slot >= 2
                || latest.width != self.output_desc.Width
                || latest.height != self.output_desc.Height
                || latest.format != self.output_desc.Format
            {
                return Err(self.poison_pipe());
            }

            let out_slot = self.output_slot;
            self.output_slot ^= 1;
            let out_tex = self.output_textures[out_slot].0;
            (*self.context.0).CopyResource(
                out_tex as *mut ID3D11Resource,
                self.shared_textures[slot].0 as *mut ID3D11Resource,
            );
            if gpu_fence_wait(&self.api, self.device.0, self.context.0, self.event_query.0).is_err()
            {
                return Err(self.poison_pipe());
            }
            self.send_ack(pipe, latest.slot)?;

            self.received_first_frame = true;
            Ok((out_tex, self.output_desc))
        }
    }

    unsafe fn read_one_frame_msg(&mut self, pipe: HANDLE, timeout_ms: u32) -> io::Result<FrameMsg> {
        let mut tag = [0u8; 1];
        match pipe_read_exact(&self.api, pipe, self.read_event.raw(), &mut tag, timeout_ms) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(e),
            Err(_) => return Err(self.poison_pipe()),
        }
        match tag[0] {
            MSG_FRAME => {
                let mut payload = [0u8; FRAME_PAYLOAD_LEN];
                if pipe_read_exact(&self.api, pipe, self.read_event.raw(), &mut payload, 200)
                    .is_err()
                {
                    return Err(self.poison_pipe());
                }
                Ok(decode_frame_payload(&payload))
            }
            MSG_CLOSED => {
                let mut payload = [0u8; CLOSED_PAYLOAD_LEN];
                let _ = pipe_read_exact(&self.api, pipe, self.read_event.raw(), &mut payload, 100);
                Err(self.poison_pipe())
            }
            MSG_ERR => {
                let mut hdr = [0u8; 6];
                let _ = pipe_read_exact(&self.api, pipe, self.read_event.raw(), &mut hdr, 100);
                Err(self.poison_pipe())
            }
            _ => Err(self.poison_pipe()),
        }
    }

    unsafe fn send_ack(&mut self, pipe: HANDLE, slot: u8) -> io::Result<()> {
        let cmd = [CMD_ACK, slot, 0, 0];
        if pipe_write_all(&self.api, pipe, self.write_event.raw(), &cmd, 500).is_err() {
            return Err(self.poison_pipe());
        }
        Ok(())
    }
}

impl Drop for WgcIpcCapturer {
    fn drop(&mut self) {
        // Close pipe first so helper's reader thread sees EOF and exits cleanly.
        self.pipe = None;
        unsafe {
            let _ = (self.api.wait_for_single_object)(self.child_process.raw(), 150);
        }
        // Dropping `_job` (JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) guarantees zero zombies.
    }
}

// --- Child Side: `--wgc-helper` Entrypoint (runs inside logged-on user session) ---

unsafe fn set_helper_dpi_awareness(api: &Win32IpcApi) {
    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = (DPI_AWARENESS_CONTEXT)-4
    if let Some(set_ctx) = api.set_dpi_awareness_context {
        if set_ctx(-4isize) != FALSE {
            return;
        }
    }
    let _ = SetProcessDPIAware();
}

unsafe fn find_adapter_and_output(
    luid_low: u32,
    luid_high: i32,
    target_device_name: &str,
) -> io::Result<(ComPtr<IDXGIAdapter1>, ComPtr<IDXGIOutput1>, DXGI_OUTPUT_DESC)> {
    let mut factory_ptr: *mut IDXGIFactory1 = ptr::null_mut();
    let hr = CreateDXGIFactory1(
        &IID_IDXGIFactory1,
        &mut factory_ptr as *mut *mut _ as *mut *mut c_void,
    );
    if hr != S_OK || factory_ptr.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("CreateDXGIFactory1 failed: {hr:#x}"),
        ));
    }
    let factory = ComPtr(factory_ptr);

    let mut ai: UINT = 0;
    loop {
        let mut adapter_ptr: *mut IDXGIAdapter1 = ptr::null_mut();
        if (*factory.0).EnumAdapters1(ai, &mut adapter_ptr) != S_OK || adapter_ptr.is_null() {
            break;
        }
        ai += 1;
        let adapter = ComPtr(adapter_ptr);
        let mut adesc: DXGI_ADAPTER_DESC1 = mem::zeroed();
        if (*adapter.0).GetDesc1(&mut adesc) != S_OK {
            continue;
        }
        if adesc.AdapterLuid.LowPart != luid_low || adesc.AdapterLuid.HighPart != luid_high {
            continue;
        }

        let mut oi: UINT = 0;
        loop {
            let mut out_ptr: *mut IDXGIOutput = ptr::null_mut();
            if (*adapter.0).EnumOutputs(oi, &mut out_ptr) != S_OK || out_ptr.is_null() {
                break;
            }
            oi += 1;
            let output = ComPtr(out_ptr);
            let mut odesc: DXGI_OUTPUT_DESC = mem::zeroed();
            if (*output.0).GetDesc(&mut odesc) != S_OK {
                continue;
            }
            let len = odesc
                .DeviceName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(odesc.DeviceName.len());
            let name = String::from_utf16_lossy(&odesc.DeviceName[..len]);
            if !name.eq_ignore_ascii_case(target_device_name) {
                continue;
            }

            let mut out1_ptr: *mut IDXGIOutput1 = ptr::null_mut();
            if (*output.0).QueryInterface(
                &IID_IDXGIOutput1,
                &mut out1_ptr as *mut *mut _ as *mut *mut c_void,
            ) != S_OK
                || out1_ptr.is_null()
            {
                continue;
            }
            return Ok((adapter, ComPtr(out1_ptr), odesc));
        }
    }

    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "Display {target_device_name} (LUID {luid_low:#x}:{luid_high:#x}) not found in user session"
        ),
    ))
}

unsafe fn create_helper_d3d11_device(
    adapter: *mut IDXGIAdapter1,
) -> io::Result<(ComPtr<ID3D11Device>, ComPtr<ID3D11DeviceContext>)> {
    let flag_sets = [
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        0,
    ];
    let mut last_hr = S_OK;
    for flags in flag_sets {
        let mut device: *mut ID3D11Device = ptr::null_mut();
        let mut context: *mut ID3D11DeviceContext = ptr::null_mut();
        last_hr = D3D11CreateDevice(
            adapter as *mut _,
            D3D_DRIVER_TYPE_UNKNOWN,
            ptr::null_mut(),
            flags,
            ptr::null(),
            0,
            D3D11_SDK_VERSION,
            &mut device,
            ptr::null_mut(),
            &mut context,
        );
        if last_hr == S_OK && !device.is_null() && !context.is_null() {
            wgc::enable_multithread_protected(device);
            return Ok((ComPtr(device), ComPtr(context)));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::Other,
        format!("D3D11CreateDevice failed: {last_hr:#x}"),
    ))
}

unsafe fn com_vtbl(obj: *mut c_void) -> *const *const c_void {
    *(obj as *const *const *const c_void)
}

unsafe fn open_kmt_shared_texture(
    device: *mut ID3D11Device,
    raw_handle: u64,
    luid: (u32, i32),
    slot: usize,
) -> io::Result<ComPtr<ID3D11Texture2D>> {
    let mut shared: *mut ID3D11Texture2D = ptr::null_mut();
    let hr = (*device).OpenSharedResource(
        raw_handle as usize as HANDLE,
        &IID_ID3D11Texture2D,
        &mut shared as *mut *mut _ as *mut *mut c_void,
    );
    if hr != S_OK || shared.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!(
                "OpenSharedResource(slot={slot}, luid={:#x}:{:#x}) failed: {hr:#x}",
                luid.0, luid.1
            ),
        ));
    }
    Ok(ComPtr(shared))
}

unsafe fn open_nt_shared_texture(
    api: &Win32IpcApi,
    device1: *mut IUnknown,
    child_process: HANDLE,
    raw_handle: u64,
    luid: (u32, i32),
    slot: usize,
) -> io::Result<ComPtr<ID3D11Texture2D>> {
    let mut dup_raw: HANDLE = ptr::null_mut();
    let ok = (api.duplicate_handle)(
        child_process,
        raw_handle as usize as HANDLE,
        (api.get_current_process)(),
        &mut dup_raw,
        0,
        FALSE,
        DUPLICATE_SAME_ACCESS,
    );
    let dup_handle = if ok != FALSE {
        OwnedHandle::new(dup_raw, api.close_handle)
    } else {
        None
    }
    .ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("DuplicateHandle(slot={slot}) failed: {}", GetLastError()),
        )
    })?;

    let vtbl = com_vtbl(device1 as *mut c_void);
    let open_fn: FnOpenSharedResource1 =
        mem::transmute(*vtbl.add(ID3D11_DEVICE1_OPEN_SHARED_RESOURCE1_SLOT));
    let mut shared: *mut c_void = ptr::null_mut();
    let hr = open_fn(
        device1 as *mut c_void,
        dup_handle.raw(),
        &IID_ID3D11Texture2D,
        &mut shared,
    );
    drop(dup_handle);
    if hr != S_OK || shared.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!(
                "OpenSharedResource1(slot={slot}, luid={:#x}:{:#x}) failed: {hr:#x}",
                luid.0, luid.1
            ),
        ));
    }
    Ok(ComPtr(shared as *mut ID3D11Texture2D))
}

unsafe fn try_create_nt_shared_ring(
    device: *mut ID3D11Device,
    close_handle: FnCloseHandle,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> io::Result<([ComPtr<ID3D11Texture2D>; 2], [u64; 2], [OwnedHandle; 2])> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET,
        CPUAccessFlags: 0,
        MiscFlags: D3D11_RESOURCE_MISC_SHARED | D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
    };

    let mut textures: [ComPtr<ID3D11Texture2D>; 2] =
        [ComPtr(ptr::null_mut()), ComPtr(ptr::null_mut())];
    let mut handles = [0u64; 2];
    let mut owned: [Option<OwnedHandle>; 2] = [None, None];

    for i in 0..2 {
        let mut tex_ptr: *mut ID3D11Texture2D = ptr::null_mut();
        let hr = (*device).CreateTexture2D(&desc, ptr::null(), &mut tex_ptr);
        if hr != S_OK || tex_ptr.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("CreateTexture2D(SHARED_NTHANDLE, slot={i}) failed: {hr:#x}"),
            ));
        }
        let tex = ComPtr(tex_ptr);

        let mut res1_ptr: *mut c_void = ptr::null_mut();
        let hr_qi = (*tex.0).QueryInterface(&IID_IDXGI_RESOURCE1, &mut res1_ptr);
        if hr_qi != S_OK || res1_ptr.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("QI(IDXGIResource1, slot={i}) failed: {hr_qi:#x}"),
            ));
        }
        let res1 = ComPtr(res1_ptr as *mut IUnknown);

        let vtbl = com_vtbl(res1.0 as *mut c_void);
        let create_fn: FnCreateSharedHandle =
            mem::transmute(*vtbl.add(IDXGI_RESOURCE1_CREATE_SHARED_HANDLE_SLOT));
        let mut sh: HANDLE = ptr::null_mut();
        let hr_sh = create_fn(
            res1.0 as *mut c_void,
            ptr::null(),
            DXGI_SHARED_RESOURCE_READ,
            ptr::null(),
            &mut sh,
        );
        let guard = if hr_sh == S_OK {
            OwnedHandle::new(sh, close_handle)
        } else {
            None
        }
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                format!("CreateSharedHandle(slot={i}) failed: {hr_sh:#x}"),
            )
        })?;

        handles[i] = guard.raw() as usize as u64;
        owned[i] = Some(guard);
        textures[i] = tex;
    }

    let [h0, h1] = owned;
    match (h0, h1) {
        (Some(g0), Some(g1)) => Ok((textures, handles, [g0, g1])),
        _ => Err(io::Error::new(
            io::ErrorKind::Other,
            "NT shared ring handle slot missing",
        )),
    }
}

unsafe fn create_kmt_shared_ring(
    device: *mut ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> io::Result<([ComPtr<ID3D11Texture2D>; 2], [u64; 2])> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET,
        CPUAccessFlags: 0,
        MiscFlags: D3D11_RESOURCE_MISC_SHARED,
    };

    let mut textures: [ComPtr<ID3D11Texture2D>; 2] =
        [ComPtr(ptr::null_mut()), ComPtr(ptr::null_mut())];
    let mut handles = [0u64; 2];

    for i in 0..2 {
        let mut tex_ptr: *mut ID3D11Texture2D = ptr::null_mut();
        let hr = (*device).CreateTexture2D(&desc, ptr::null(), &mut tex_ptr);
        if hr != S_OK || tex_ptr.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                format!("CreateTexture2D(SHARED, slot={i}) failed: {hr:#x}"),
            ));
        }
        let tex = ComPtr(tex_ptr);

        let mut res_ptr: *mut IDXGIResource = ptr::null_mut();
        let hr_qi = (*tex.0).QueryInterface(
            &IID_IDXGIResource,
            &mut res_ptr as *mut *mut _ as *mut *mut c_void,
        );
        if hr_qi != S_OK || res_ptr.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                format!("QI(IDXGIResource, slot={i}) failed: {hr_qi:#x}"),
            ));
        }
        let res = ComPtr(res_ptr);

        let mut sh: HANDLE = ptr::null_mut();
        let hr_sh = (*res.0).GetSharedHandle(&mut sh);
        if hr_sh != S_OK || sh.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                format!("GetSharedHandle(slot={i}) failed: {hr_sh:#x}"),
            ));
        }

        textures[i] = tex;
        handles[i] = sh as usize as u64;
    }

    Ok((textures, handles))
}

unsafe fn create_shared_ring(
    device: *mut ID3D11Device,
    close_handle: FnCloseHandle,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> io::Result<([ComPtr<ID3D11Texture2D>; 2], [u64; 2], Option<[OwnedHandle; 2]>)> {
    if let Ok((textures, handles, owned)) =
        try_create_nt_shared_ring(device, close_handle, width, height, format)
    {
        return Ok((textures, handles, Some(owned)));
    }
    let (textures, handles) = create_kmt_shared_ring(device, width, height, format)?;
    Ok((textures, handles, None))
}

struct SlotRingState {
    busy: [bool; 2],
    stopped: bool,
}

/// Runs the user-session WGC helper process (`--wgc-helper`).
///
/// Expected args: `<pipe_name> <luid_low> <luid_high> <device_name> <width> <height> <allow_hdr>`
pub fn run_wgc_helper(args: &[String]) -> i32 {
    if args.len() < 7 {
        return 2;
    }
    let pipe_name = &args[0];
    let luid_low: u32 = match args[1].parse() {
        Ok(v) => v,
        Err(_) => return 2,
    };
    let luid_high: i32 = match args[2].parse() {
        Ok(v) => v,
        Err(_) => return 2,
    };
    let device_name = &args[3];
    if device_name.trim().is_empty() {
        return 2;
    }
    let width: u32 = match args[4].parse() {
        Ok(v) if v > 0 => v,
        _ => return 2,
    };
    let height: u32 = match args[5].parse() {
        Ok(v) if v > 0 => v,
        _ => return 2,
    };
    let allow_hdr = args[6] != "0";

    let api = match load_ipc_api() {
        Ok(a) => a,
        Err(_) => return 3,
    };

    unsafe {
        set_helper_dpi_awareness(&api);

        let pipe_w = to_wide(pipe_name);
        let pipe_raw = (api.create_file_w)(
            pipe_w.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            ptr::null_mut(),
        );
        let pipe = match OwnedHandle::new(pipe_raw, api.close_handle) {
            Some(p) => p,
            None => return 4,
        };
        let write_event = match create_manual_event(&api) {
            Ok(e) => e,
            Err(_) => return 5,
        };
        let read_event = match create_manual_event(&api) {
            Ok(e) => e,
            Err(_) => return 5,
        };

        let send_err = |msg: &str| {
            let pkt = encode_err(0, msg);
            let _ = pipe_write_all(&api, pipe.raw(), write_event.raw(), &pkt, 500);
        };

        let (adapter, output1, odesc) = match find_adapter_and_output(luid_low, luid_high, device_name)
        {
            Ok(v) => v,
            Err(e) => {
                send_err(&e.to_string());
                return 6;
            }
        };

        let (device, context) = match create_helper_d3d11_device(adapter.0) {
            Ok(v) => v,
            Err(e) => {
                send_err(&e.to_string());
                return 7;
            }
        };

        let output_for_hdr = if allow_hdr {
            output1.0
        } else {
            ptr::null_mut()
        };
        let mut wgc_cap = match WgcCapturer::new(
            device.0,
            context.0,
            output_for_hdr,
            odesc.Monitor,
            width as usize,
            height as usize,
        ) {
            Ok(c) => c,
            Err(e) => {
                send_err(&e.to_string());
                return 8;
            }
        };

        let (cap_w, cap_h) = wgc_cap.capture_size();
        let cap_fmt = wgc_cap.pixel_format();
        let (shared_textures, shared_handles, nt_handles) =
            match create_shared_ring(device.0, api.close_handle, cap_w, cap_h, cap_fmt) {
                Ok(v) => v,
                Err(e) => {
                    send_err(&e.to_string());
                    return 9;
                }
            };

        let event_query = match create_event_query(device.0) {
            Ok(q) => q,
            Err(e) => {
                send_err(&e.to_string());
                return 10;
            }
        };

        let mut ready_flags = 0u32;
        if cap_fmt != DXGI_FORMAT_B8G8R8A8_UNORM {
            ready_flags |= READY_FLAG_HDR;
        }
        if nt_handles.is_some() {
            ready_flags |= READY_FLAG_NTHANDLE;
        }
        let ready_pkt = encode_ready(&ReadyMsg {
            width: cap_w,
            height: cap_h,
            format: cap_fmt,
            handle0: shared_handles[0],
            handle1: shared_handles[1],
            flags: ready_flags,
        });
        if pipe_write_all(&api, pipe.raw(), write_event.raw(), &ready_pkt, 1000).is_err() {
            return 11;
        }
        if let Some(owned_nt) = nt_handles {
            let mut ack = [0u8; CMD_PACKET_LEN];
            if pipe_read_exact(
                &api,
                pipe.raw(),
                read_event.raw(),
                &mut ack,
                HELPER_CONNECT_TIMEOUT_MS as u32,
            )
            .is_err()
                || ack[0] != CMD_HANDLES_OPENED
            {
                return 12;
            }
            // Both kernel NT handles are now opened by parent; close immediately for zero lingering handles.
            drop(owned_nt);
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let ring = Arc::new((
            Mutex::new(SlotRingState {
                busy: [false, false],
                stopped: false,
            }),
            Condvar::new(),
        ));
        let cancel_token = wgc_cap.cancel_token();

        // Dedicated reader thread consumes parent ACKs and detects pipe closure
        // immediately even when the desktop is completely static.
        let pipe_addr = pipe.raw() as usize;
        let read_ev_addr = read_event.raw() as usize;
        let stop_reader = stop_flag.clone();
        let ring_reader = ring.clone();
        let reader_thread = thread::spawn(move || {
            let mut cmd = [0u8; CMD_PACKET_LEN];
            while !stop_reader.load(Ordering::Acquire) {
                match pipe_read_exact(
                    &api,
                    pipe_addr as HANDLE,
                    read_ev_addr as HANDLE,
                    &mut cmd,
                    500,
                ) {
                    Ok(()) => {
                        if cmd[0] == CMD_ACK && (cmd[1] as usize) < 2 {
                            let mut guard = match ring_reader.0.lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            guard.busy[cmd[1] as usize] = false;
                            ring_reader.1.notify_all();
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                    Err(_) => break,
                }
            }
            stop_reader.store(true, Ordering::Release);
            cancel_token.cancel();
            let mut guard = match ring_reader.0.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.stopped = true;
            ring_reader.1.notify_all();
        });

        struct ReaderThreadGuard {
            stop_flag: Arc<AtomicBool>,
            cancel_io_ex: FnCancelIoEx,
            pipe: HANDLE,
            handle: Option<thread::JoinHandle<()>>,
        }

        impl Drop for ReaderThreadGuard {
            fn drop(&mut self) {
                self.stop_flag.store(true, Ordering::Release);
                unsafe {
                    let _ = (self.cancel_io_ex)(self.pipe, ptr::null_mut());
                }
                if let Some(h) = self.handle.take() {
                    let _ = h.join();
                }
            }
        }

        let reader_guard = ReaderThreadGuard {
            stop_flag: stop_flag.clone(),
            cancel_io_ex: api.cancel_io_ex,
            pipe: pipe.raw(),
            handle: Some(reader_thread),
        };

        let mut next_pref_slot: usize = 0;
        while !stop_flag.load(Ordering::Acquire) {
            match wgc_cap.acquire_texture(200) {
                Ok((src_tex, desc)) => {
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    if desc.Width != cap_w || desc.Height != cap_h || desc.Format != cap_fmt {
                        let closed_pkt = [MSG_CLOSED, 2, 0, 0];
                        let _ = pipe_write_all(&api, pipe.raw(), write_event.raw(), &closed_pkt, 200);
                        break;
                    }

                    // Pick a free ping-pong slot; wait until parent ACKs a slot so
                    // the final static frame is never lost (WGC's 2-buffer frame pool
                    // naturally coalesces intermediate frames while waiting).
                    let chosen_slot = {
                        let mut guard = match ring.0.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        loop {
                            if guard.stopped || stop_flag.load(Ordering::Acquire) {
                                break None;
                            }
                            let mut picked = None;
                            for cand in [next_pref_slot, next_pref_slot ^ 1] {
                                if !guard.busy[cand] {
                                    guard.busy[cand] = true;
                                    picked = Some(cand);
                                    break;
                                }
                            }
                            if let Some(slot) = picked {
                                break Some(slot);
                            }
                            let (g2, _) = match ring
                                .1
                                .wait_timeout(guard, Duration::from_millis(50))
                            {
                                Ok(r) => r,
                                Err(p) => p.into_inner(),
                            };
                            guard = g2;
                        }
                    };

                    let slot = match chosen_slot {
                        Some(s) => s,
                        None => break,
                    };
                    next_pref_slot = slot ^ 1;

                    (*context.0).CopyResource(
                        shared_textures[slot].0 as *mut ID3D11Resource,
                        src_tex as *mut ID3D11Resource,
                    );
                    if gpu_fence_wait(&api, device.0, context.0, event_query.0).is_err() {
                        let closed_pkt = [MSG_CLOSED, 3, 0, 0];
                        let _ =
                            pipe_write_all(&api, pipe.raw(), write_event.raw(), &closed_pkt, 200);
                        break;
                    }

                    let pkt = encode_frame(&FrameMsg {
                        slot: slot as u8,
                        width: desc.Width,
                        height: desc.Height,
                        format: desc.Format,
                    });
                    if pipe_write_all(&api, pipe.raw(), write_event.raw(), &pkt, 1000).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(_) => {
                    let closed_pkt = [MSG_CLOSED, 1, 0, 0];
                    let _ = pipe_write_all(&api, pipe.raw(), write_event.raw(), &closed_pkt, 200);
                    break;
                }
            }
        }

        drop(reader_guard);
        drop(wgc_cap);
        drop(event_query);
        drop(shared_textures);
    }

    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win32_ipc_struct_abi_sizes() {
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(mem::size_of::<StartupInfoW>(), 104);
            assert_eq!(mem::size_of::<ProcessInformation>(), 24);
            assert_eq!(mem::size_of::<SecurityAttributes>(), 24);
            assert_eq!(mem::size_of::<Overlapped>(), 32);
            assert_eq!(mem::size_of::<JobObjectBasicLimitInformation>(), 64);
            assert_eq!(mem::size_of::<JobObjectExtendedLimitInformation>(), 144);
            assert_eq!(mem::size_of::<ProcessEntry32W>(), 568);
        }
        #[cfg(target_pointer_width = "32")]
        {
            assert_eq!(mem::size_of::<StartupInfoW>(), 68);
            assert_eq!(mem::size_of::<ProcessInformation>(), 16);
            assert_eq!(mem::size_of::<SecurityAttributes>(), 12);
            assert_eq!(mem::size_of::<Overlapped>(), 20);
            assert_eq!(mem::size_of::<JobObjectBasicLimitInformation>(), 48);
            assert_eq!(mem::size_of::<JobObjectExtendedLimitInformation>(), 112);
            assert_eq!(mem::size_of::<ProcessEntry32W>(), 556);
        }
    }

    #[test]
    fn wire_packet_roundtrip() {
        let ready = ReadyMsg {
            width: 3440,
            height: 1440,
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            handle0: 0x8000_0c02,
            handle1: 0xc000_2002,
            flags: READY_FLAG_HDR | READY_FLAG_NTHANDLE,
        };
        let encoded = encode_ready(&ready);
        assert_eq!(encoded[0], MSG_READY);
        let mut payload = [0u8; READY_PAYLOAD_LEN];
        payload.copy_from_slice(&encoded[1..]);
        assert_eq!(decode_ready_payload(&payload), ready);

        let frame = FrameMsg {
            slot: 1,
            width: 3440,
            height: 1440,
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
        };
        let f_enc = encode_frame(&frame);
        assert_eq!(f_enc[0], MSG_FRAME);
        let mut f_pay = [0u8; FRAME_PAYLOAD_LEN];
        f_pay.copy_from_slice(&f_enc[1..]);
        assert_eq!(decode_frame_payload(&f_pay), frame);
    }

    #[test]
    fn win_arg_quoting() {
        assert_eq!(
            quote_win_arg(r"C:\Program Files\RustDesk\rustdesk.exe"),
            r#""C:\Program Files\RustDesk\rustdesk.exe""#
        );
        assert_eq!(quote_win_arg(r"\\.\DISPLAY10"), r#""\\.\DISPLAY10""#);
        assert_eq!(quote_win_arg(r#"a "b" c\"#), r#""a \"b\" c\\""#);
    }

    #[test]
    fn pipe_sddl_validation() {
        assert_eq!(
            build_pipe_sddl("S-1-5-21-3623811015-3361044348-30300820-1013").unwrap(),
            "D:(A;;GA;;;SY)(A;;GRGW;;;S-1-5-21-3623811015-3361044348-30300820-1013)"
        );
        assert!(build_pipe_sddl("IU").is_err());
        assert!(build_pipe_sddl("S-1-").is_err());
        assert!(build_pipe_sddl("S-1-SSS").is_err());
        assert!(build_pipe_sddl("S-1-5-21)(A;;GA;;;WD").is_err());
        assert!(build_pipe_sddl("").is_err());
    }
}
