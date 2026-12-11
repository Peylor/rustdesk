//! Zero-dependency Windows.Graphics.Capture (WGC) backend for `libs/scrap`.
//!
//! Uses runtime-loaded `combase.dll` and `d3d11.dll` (matching `hdr.rs`) so
//! `Cargo.toml`/`Cargo.lock` remain untouched and older Windows versions
//! gracefully fall back to DXGI Desktop Duplication or GDI.

use super::ComPtr;
use hbb_common::log;
use std::{
    env, io, mem, ptr,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Condvar, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use winapi::{
    ctypes::c_void,
    shared::{
        dxgi::{IDXGIFactory1, DXGI_OUTPUT_DESC},
        dxgi1_2::IDXGIOutput1,
        dxgi1_6::{IDXGIOutput6, IID_IDXGIOutput6, DXGI_OUTPUT_DESC1},
        dxgiformat::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT},
        dxgitype::{DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_SAMPLE_DESC},
        guiddef::{GUID, REFIID},
        minwindef::{BOOL, DWORD, FALSE, HMODULE, TRUE, UINT, ULONG},
        ntdef::{LPCWSTR, WCHAR},
        windef::HMONITOR,
        winerror::S_OK,
    },
    um::{
        d3d11::{
            ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET,
            D3D11_BIND_SHADER_RESOURCE, D3D11_RESOURCE_MISC_SHARED, D3D11_TEXTURE2D_DESC,
            D3D11_USAGE_DEFAULT, IID_ID3D11Texture2D,
        },
        libloaderapi::{
            GetModuleHandleExW, GetProcAddress, LoadLibraryExW,
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        },
        unknwnbase::IUnknown,
        winnt::HRESULT,
    },
};

const ENV_CAPTURE_BACKEND: &str = "RUSTDESK_WIN_CAPTURE_BACKEND";
const RO_INIT_MULTITHREADED: u32 = 1;
const S_FALSE: HRESULT = 1;
const E_NOINTERFACE: HRESULT = 0x8000_4002u32 as HRESULT;
const E_POINTER: HRESULT = 0x8000_4003u32 as HRESULT;
const RPC_E_CHANGED_MODE: HRESULT = 0x8001_0106u32 as HRESULT;
const UOI_NAME: i32 = 2;
const WGC_FRAME_POOL_BUFFERS: i32 = 2;
const HDR_STATE_CHECK_INTERVAL: Duration = Duration::from_secs(1);
// Give DWM enough time to deliver the very first WGC frame on cold startup so
// video_service's 3-WouldBlock `try_gdi` guard does not falsely drop to GDI.
const FIRST_FRAME_MIN_WAIT_MS: u64 = 250;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureBackendPreference {
    Auto,
    Wgc,
    Dxgi,
    Gdi,
}

impl CaptureBackendPreference {
    pub fn from_env() -> Self {
        match env::var(ENV_CAPTURE_BACKEND) {
            Ok(val) => Self::parse(&val),
            Err(_) => Self::Auto,
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "wgc" => Self::Wgc,
            "dxgi" => Self::Dxgi,
            "gdi" => Self::Gdi,
            _ => Self::Auto,
        }
    }

    pub fn should_try_wgc(self) -> bool {
        matches!(self, Self::Auto | Self::Wgc)
    }
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> DWORD;
}

#[link(name = "user32")]
extern "system" {
    fn GetThreadDesktop(dwThreadId: DWORD) -> *mut c_void;
    fn GetUserObjectInformationW(
        hObj: *mut c_void,
        nIndex: i32,
        pvInfo: *mut c_void,
        nLength: DWORD,
        lpnLengthNeeded: *mut DWORD,
    ) -> BOOL;
}

const fn make_guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> GUID {
    GUID {
        Data1: d1,
        Data2: d2,
        Data3: d3,
        Data4: d4,
    }
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.Data1 == b.Data1 && a.Data2 == b.Data2 && a.Data3 == b.Data3 && a.Data4 == b.Data4
}

// Verified against Windows SDK 10.0.22621.0 headers.
const IID_IUNKNOWN: GUID = make_guid(0x0000_0000, 0x0000, 0x0000, [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);
const IID_IAGILEOBJECT: GUID = make_guid(0x94ea_2b94, 0xe9cc, 0x49e0, [0xc0, 0xff, 0xee, 0x64, 0xca, 0x8f, 0x5b, 0x90]);
const IID_ID3D10MULTITHREAD: GUID = make_guid(0x9b7e_4e00, 0x342c, 0x4106, [0xa1, 0x9f, 0x4f, 0x27, 0x04, 0xf6, 0x89, 0xf0]);
const IID_IDXGIDEVICE: GUID = make_guid(0x54ec_77fa, 0x1377, 0x44e6, [0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c]);
const IID_ICLOSABLE: GUID = make_guid(0x30d5_a829, 0x7fa4, 0x4026, [0x83, 0xbb, 0xd7, 0x5b, 0xae, 0x4e, 0xa9, 0x9e]);
const IID_IGRAPHICS_CAPTURE_ITEM_INTEROP: GUID =
    make_guid(0x3628_e81b, 0x3cac, 0x4c60, [0xb7, 0xf4, 0x23, 0xce, 0x0e, 0x0c, 0x33, 0x56]);
const IID_IGRAPHICS_CAPTURE_ITEM: GUID =
    make_guid(0x79c3_f95b, 0x31f7, 0x4ec2, [0xa4, 0x64, 0x63, 0x2e, 0xf5, 0xd3, 0x07, 0x60]);
const IID_IGRAPHICS_CAPTURE_SESSION_STATICS: GUID =
    make_guid(0x2224_a540, 0x5974, 0x49aa, [0xb2, 0x32, 0x08, 0x82, 0x53, 0x6f, 0x4c, 0xb5]);
const IID_IGRAPHICS_CAPTURE_SESSION2: GUID =
    make_guid(0x2c39_ae40, 0x7d2e, 0x5044, [0x80, 0x4e, 0x8b, 0x67, 0x99, 0xd4, 0xcf, 0x9e]);
const IID_IGRAPHICS_CAPTURE_SESSION3: GUID =
    make_guid(0xf2cd_d966, 0x22ae, 0x5ea1, [0x95, 0x96, 0x3a, 0x28, 0x93, 0x44, 0xc3, 0xbe]);
const IID_IDIRECT3D11_CAPTURE_FRAME_POOL_STATICS2: GUID =
    make_guid(0x589b_103f, 0x6bbc, 0x5df5, [0xa9, 0x91, 0x02, 0xe2, 0x8b, 0x3b, 0x66, 0xd5]);
const IID_IDIRECT3D_DXGI_INTERFACE_ACCESS: GUID =
    make_guid(0xa9b3_d012, 0x3df2, 0x4ee3, [0xb8, 0xd1, 0x86, 0x95, 0xf4, 0x57, 0xd3, 0xc1]);
const IID_FRAME_ARRIVED_HANDLER: GUID =
    make_guid(0x51a9_47f7, 0x79cf, 0x5a3e, [0xa3, 0xa5, 0x12, 0x89, 0xcf, 0xa6, 0xdf, 0xe8]);
const IID_ITEM_CLOSED_HANDLER: GUID =
    make_guid(0xe9c6_10c0, 0xa68c, 0x5bd9, [0x80, 0x21, 0x85, 0x89, 0x34, 0x6e, 0xee, 0xe2]);

type HSTRING = *mut c_void;

#[cfg(target_pointer_width = "64")]
#[repr(C)]
struct HStringHeader {
    _reserved: [usize; 3],
}

#[cfg(target_pointer_width = "32")]
#[repr(C)]
struct HStringHeader {
    _reserved: [usize; 5],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SizeInt32 {
    width: i32,
    height: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct EventRegistrationToken {
    value: i64,
}

// --- Raw COM VTables (matching Windows SDK 10.0.22621.0) ---

#[allow(dead_code)]
#[repr(C)]
struct ID3D10MultithreadVtbl {
    query_interface: unsafe extern "system" fn(*mut ID3D10Multithread, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut ID3D10Multithread) -> ULONG,
    release: unsafe extern "system" fn(*mut ID3D10Multithread) -> ULONG,
    enter: unsafe extern "system" fn(*mut ID3D10Multithread),
    leave: unsafe extern "system" fn(*mut ID3D10Multithread),
    set_multithread_protected: unsafe extern "system" fn(*mut ID3D10Multithread, BOOL) -> BOOL,
    get_multithread_protected: unsafe extern "system" fn(*mut ID3D10Multithread) -> BOOL,
}

#[repr(C)]
struct ID3D10Multithread {
    lp_vtbl: *const ID3D10MultithreadVtbl,
}

#[allow(dead_code)]
#[repr(C)]
struct IClosableVtbl {
    query_interface: unsafe extern "system" fn(*mut IClosable, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IClosable) -> ULONG,
    release: unsafe extern "system" fn(*mut IClosable) -> ULONG,
    get_iids: *const c_void,
    get_runtime_class_name: *const c_void,
    get_trust_level: *const c_void,
    close: unsafe extern "system" fn(*mut IClosable) -> HRESULT,
}

#[repr(C)]
struct IClosable {
    lp_vtbl: *const IClosableVtbl,
}

#[allow(dead_code)]
#[repr(C)]
struct IGraphicsCaptureSessionStaticsVtbl {
    query_interface: unsafe extern "system" fn(*mut IGraphicsCaptureSessionStatics, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IGraphicsCaptureSessionStatics) -> ULONG,
    release: unsafe extern "system" fn(*mut IGraphicsCaptureSessionStatics) -> ULONG,
    get_iids: *const c_void,
    get_runtime_class_name: *const c_void,
    get_trust_level: *const c_void,
    is_supported: unsafe extern "system" fn(*mut IGraphicsCaptureSessionStatics, *mut u8) -> HRESULT,
}

#[repr(C)]
struct IGraphicsCaptureSessionStatics {
    lp_vtbl: *const IGraphicsCaptureSessionStaticsVtbl,
}

#[allow(dead_code)]
#[repr(C)]
struct IGraphicsCaptureItemInteropVtbl {
    query_interface: unsafe extern "system" fn(*mut IGraphicsCaptureItemInterop, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IGraphicsCaptureItemInterop) -> ULONG,
    release: unsafe extern "system" fn(*mut IGraphicsCaptureItemInterop) -> ULONG,
    create_for_window: *const c_void,
    create_for_monitor: unsafe extern "system" fn(
        *mut IGraphicsCaptureItemInterop,
        HMONITOR,
        REFIID,
        *mut *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
struct IGraphicsCaptureItemInterop {
    lp_vtbl: *const IGraphicsCaptureItemInteropVtbl,
}

#[allow(dead_code)]
#[repr(C)]
struct IGraphicsCaptureItemVtbl {
    query_interface: unsafe extern "system" fn(*mut IGraphicsCaptureItem, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IGraphicsCaptureItem) -> ULONG,
    release: unsafe extern "system" fn(*mut IGraphicsCaptureItem) -> ULONG,
    get_iids: *const c_void,
    get_runtime_class_name: *const c_void,
    get_trust_level: *const c_void,
    get_display_name: *const c_void,
    get_size: unsafe extern "system" fn(*mut IGraphicsCaptureItem, *mut SizeInt32) -> HRESULT,
    add_closed: unsafe extern "system" fn(
        *mut IGraphicsCaptureItem,
        *mut EventHandler,
        *mut EventRegistrationToken,
    ) -> HRESULT,
    remove_closed: unsafe extern "system" fn(*mut IGraphicsCaptureItem, EventRegistrationToken) -> HRESULT,
}

#[repr(C)]
struct IGraphicsCaptureItem {
    lp_vtbl: *const IGraphicsCaptureItemVtbl,
}

#[allow(dead_code)]
#[repr(C)]
struct IDirect3D11CaptureFramePoolStatics2Vtbl {
    query_interface: unsafe extern "system" fn(*mut IDirect3D11CaptureFramePoolStatics2, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IDirect3D11CaptureFramePoolStatics2) -> ULONG,
    release: unsafe extern "system" fn(*mut IDirect3D11CaptureFramePoolStatics2) -> ULONG,
    get_iids: *const c_void,
    get_runtime_class_name: *const c_void,
    get_trust_level: *const c_void,
    create_free_threaded: unsafe extern "system" fn(
        *mut IDirect3D11CaptureFramePoolStatics2,
        *mut IUnknown,
        i32,
        i32,
        SizeInt32,
        *mut *mut IDirect3D11CaptureFramePool,
    ) -> HRESULT,
}

#[repr(C)]
struct IDirect3D11CaptureFramePoolStatics2 {
    lp_vtbl: *const IDirect3D11CaptureFramePoolStatics2Vtbl,
}

#[allow(dead_code)]
#[repr(C)]
struct IDirect3D11CaptureFramePoolVtbl {
    query_interface: unsafe extern "system" fn(*mut IDirect3D11CaptureFramePool, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IDirect3D11CaptureFramePool) -> ULONG,
    release: unsafe extern "system" fn(*mut IDirect3D11CaptureFramePool) -> ULONG,
    get_iids: *const c_void,
    get_runtime_class_name: *const c_void,
    get_trust_level: *const c_void,
    recreate: unsafe extern "system" fn(
        *mut IDirect3D11CaptureFramePool,
        *mut IUnknown,
        i32,
        i32,
        SizeInt32,
    ) -> HRESULT,
    try_get_next_frame: unsafe extern "system" fn(
        *mut IDirect3D11CaptureFramePool,
        *mut *mut IDirect3D11CaptureFrame,
    ) -> HRESULT,
    add_frame_arrived: unsafe extern "system" fn(
        *mut IDirect3D11CaptureFramePool,
        *mut EventHandler,
        *mut EventRegistrationToken,
    ) -> HRESULT,
    remove_frame_arrived: unsafe extern "system" fn(
        *mut IDirect3D11CaptureFramePool,
        EventRegistrationToken,
    ) -> HRESULT,
    create_capture_session: unsafe extern "system" fn(
        *mut IDirect3D11CaptureFramePool,
        *mut IGraphicsCaptureItem,
        *mut *mut IGraphicsCaptureSession,
    ) -> HRESULT,
    get_dispatcher_queue: *const c_void,
}

#[repr(C)]
struct IDirect3D11CaptureFramePool {
    lp_vtbl: *const IDirect3D11CaptureFramePoolVtbl,
}

#[allow(dead_code)]
#[repr(C)]
struct IDirect3D11CaptureFrameVtbl {
    query_interface: unsafe extern "system" fn(*mut IDirect3D11CaptureFrame, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IDirect3D11CaptureFrame) -> ULONG,
    release: unsafe extern "system" fn(*mut IDirect3D11CaptureFrame) -> ULONG,
    get_iids: *const c_void,
    get_runtime_class_name: *const c_void,
    get_trust_level: *const c_void,
    get_surface: unsafe extern "system" fn(*mut IDirect3D11CaptureFrame, *mut *mut IUnknown) -> HRESULT,
    get_system_relative_time: unsafe extern "system" fn(*mut IDirect3D11CaptureFrame, *mut i64) -> HRESULT,
    get_content_size: unsafe extern "system" fn(*mut IDirect3D11CaptureFrame, *mut SizeInt32) -> HRESULT,
}

#[repr(C)]
struct IDirect3D11CaptureFrame {
    lp_vtbl: *const IDirect3D11CaptureFrameVtbl,
}

#[allow(dead_code)]
#[repr(C)]
struct IGraphicsCaptureSessionVtbl {
    query_interface: unsafe extern "system" fn(*mut IGraphicsCaptureSession, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IGraphicsCaptureSession) -> ULONG,
    release: unsafe extern "system" fn(*mut IGraphicsCaptureSession) -> ULONG,
    get_iids: *const c_void,
    get_runtime_class_name: *const c_void,
    get_trust_level: *const c_void,
    start_capture: unsafe extern "system" fn(*mut IGraphicsCaptureSession) -> HRESULT,
}

#[repr(C)]
struct IGraphicsCaptureSession {
    lp_vtbl: *const IGraphicsCaptureSessionVtbl,
}

#[allow(dead_code)]
#[repr(C)]
struct IGraphicsCaptureSession2Vtbl {
    query_interface: unsafe extern "system" fn(*mut IGraphicsCaptureSession2, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IGraphicsCaptureSession2) -> ULONG,
    release: unsafe extern "system" fn(*mut IGraphicsCaptureSession2) -> ULONG,
    get_iids: *const c_void,
    get_runtime_class_name: *const c_void,
    get_trust_level: *const c_void,
    get_is_cursor_capture_enabled: unsafe extern "system" fn(*mut IGraphicsCaptureSession2, *mut u8) -> HRESULT,
    put_is_cursor_capture_enabled: unsafe extern "system" fn(*mut IGraphicsCaptureSession2, u8) -> HRESULT,
}

#[repr(C)]
struct IGraphicsCaptureSession2 {
    lp_vtbl: *const IGraphicsCaptureSession2Vtbl,
}

#[allow(dead_code)]
#[repr(C)]
struct IGraphicsCaptureSession3Vtbl {
    query_interface: unsafe extern "system" fn(*mut IGraphicsCaptureSession3, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IGraphicsCaptureSession3) -> ULONG,
    release: unsafe extern "system" fn(*mut IGraphicsCaptureSession3) -> ULONG,
    get_iids: *const c_void,
    get_runtime_class_name: *const c_void,
    get_trust_level: *const c_void,
    get_is_border_required: unsafe extern "system" fn(*mut IGraphicsCaptureSession3, *mut u8) -> HRESULT,
    put_is_border_required: unsafe extern "system" fn(*mut IGraphicsCaptureSession3, u8) -> HRESULT,
}

#[repr(C)]
struct IGraphicsCaptureSession3 {
    lp_vtbl: *const IGraphicsCaptureSession3Vtbl,
}

#[allow(dead_code)]
#[repr(C)]
struct IDirect3DDxgiInterfaceAccessVtbl {
    query_interface: unsafe extern "system" fn(*mut IDirect3DDxgiInterfaceAccess, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IDirect3DDxgiInterfaceAccess) -> ULONG,
    release: unsafe extern "system" fn(*mut IDirect3DDxgiInterfaceAccess) -> ULONG,
    get_interface: unsafe extern "system" fn(
        *mut IDirect3DDxgiInterfaceAccess,
        REFIID,
        *mut *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
struct IDirect3DDxgiInterfaceAccess {
    lp_vtbl: *const IDirect3DDxgiInterfaceAccessVtbl,
}

// --- Runtime-loaded WinRT / D3D11 Interop APIs ---

type RoInitializeFn = unsafe extern "system" fn(u32) -> HRESULT;
type RoUninitializeFn = unsafe extern "system" fn();
type RoGetActivationFactoryFn = unsafe extern "system" fn(HSTRING, REFIID, *mut *mut c_void) -> HRESULT;
type WindowsCreateStringReferenceFn =
    unsafe extern "system" fn(LPCWSTR, UINT, *mut HStringHeader, *mut HSTRING) -> HRESULT;
type CreateDirect3D11DeviceFromDXGIDeviceFn =
    unsafe extern "system" fn(*mut IUnknown, *mut *mut IUnknown) -> HRESULT;

#[derive(Clone, Copy)]
struct WinRtApi {
    ro_initialize: RoInitializeFn,
    ro_uninitialize: RoUninitializeFn,
    ro_get_activation_factory: RoGetActivationFactoryFn,
    windows_create_string_reference: WindowsCreateStringReferenceFn,
    create_d3d11_device_from_dxgi: CreateDirect3D11DeviceFromDXGIDeviceFn,
}

static WINRT_API: OnceLock<Result<WinRtApi, String>> = OnceLock::new();

fn load_winrt_api() -> io::Result<WinRtApi> {
    WINRT_API
        .get_or_init(|| unsafe { find_winrt_api() })
        .clone()
        .map_err(|e| io::Error::new(io::ErrorKind::Unsupported, e))
}

unsafe fn load_system32_dll(name: &str) -> Result<HMODULE, String> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let module = LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
    if module.is_null() {
        return Err(format!("{name} not available"));
    }
    Ok(module)
}

unsafe fn load_proc<T>(module: HMODULE, dll: &str, proc: &[u8]) -> Result<T, String> {
    let f = GetProcAddress(module, proc.as_ptr() as _);
    if f.is_null() {
        return Err(format!(
            "{} not exported by {dll}",
            String::from_utf8_lossy(proc.strip_suffix(b"\0").unwrap_or(proc))
        ));
    }
    Ok(mem::transmute_copy(&f))
}

unsafe fn find_winrt_api() -> Result<WinRtApi, String> {
    let combase = load_system32_dll("combase.dll")?;
    let d3d11 = load_system32_dll("d3d11.dll")?;
    Ok(WinRtApi {
        ro_initialize: load_proc(combase, "combase.dll", b"RoInitialize\0")?,
        ro_uninitialize: load_proc(combase, "combase.dll", b"RoUninitialize\0")?,
        ro_get_activation_factory: load_proc(combase, "combase.dll", b"RoGetActivationFactory\0")?,
        windows_create_string_reference: load_proc(
            combase,
            "combase.dll",
            b"WindowsCreateStringReference\0",
        )?,
        create_d3d11_device_from_dxgi: load_proc(
            d3d11,
            "d3d11.dll",
            b"CreateDirect3D11DeviceFromDXGIDevice\0",
        )?,
    })
}

/// Enable D3D11 driver-level multithread protection immediately after device
/// creation. `hwcodec`'s FFmpeg D3D11VA context uses no-op lock callbacks and
/// relies on `ID3D10Multithread::SetMultithreadProtected(TRUE)`.
pub unsafe fn enable_multithread_protected(device: *mut ID3D11Device) -> bool {
    if device.is_null() {
        return false;
    }
    let mut mt: *mut ID3D10Multithread = ptr::null_mut();
    let hr = (*(device as *mut IUnknown)).QueryInterface(
        &IID_ID3D10MULTITHREAD,
        &mut mt as *mut *mut _ as *mut *mut c_void,
    );
    if hr != S_OK || mt.is_null() {
        return false;
    }
    let mt = ComPtr(mt);
    ((*(*mt.0).lp_vtbl).set_multithread_protected)(mt.0, TRUE);
    ((*(*mt.0).lp_vtbl).get_multithread_protected)(mt.0) != FALSE
}

/// WGC only works on the interactive user `"Default"` desktop; on Session 0,
/// UAC (`Winlogon`), or lockscreen desktops it cannot capture frames.
pub(crate) fn is_default_interactive_desktop() -> bool {
    unsafe {
        let hdesk = GetThreadDesktop(GetCurrentThreadId());
        if hdesk.is_null() {
            return false;
        }
        let mut buf: [WCHAR; 64] = [0; 64];
        let mut needed: DWORD = 0;
        let ok = GetUserObjectInformationW(
            hdesk,
            UOI_NAME,
            buf.as_mut_ptr() as *mut c_void,
            (buf.len() * mem::size_of::<WCHAR>()) as DWORD,
            &mut needed,
        );
        if ok == FALSE {
            return false;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let name = String::from_utf16_lossy(&buf[..len]);
        name.eq_ignore_ascii_case("Default")
    }
}

unsafe fn pin_graphics_capture_dll(factory: *mut c_void) {
    // Windows 10 `GraphicsCapture.dll` (10.0.19041.x) can still have in-flight
    // WinRT threadpool/callback releases executing inside its code pages when
    // `RoUninitialize()` drops the last WinRT apartment reference and unloads
    // the DLL, causing `BEX64 / 0xc0000005` (`GraphicsCapture.dll_unloaded`).
    // Pin the implementing module for process lifetime to prevent premature unload.
    static PINNED: AtomicBool = AtomicBool::new(false);
    if PINNED.load(Ordering::Acquire) {
        return;
    }
    let mut pinned_any = false;
    if !factory.is_null() {
        let vtbl = (*(factory as *mut IUnknown)).lpVtbl;
        if !vtbl.is_null() {
            let mut hmod: HMODULE = ptr::null_mut();
            if GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                vtbl as LPCWSTR,
                &mut hmod,
            ) != FALSE
            {
                pinned_any = true;
            }
        }
    }
    // Also pin `GraphicsCapture.dll` by name in case `factory` is a marshaled
    // COM proxy whose vtable lives in `combase.dll`.
    let wide: Vec<u16> = "GraphicsCapture.dll\0".encode_utf16().collect();
    let mut hmod: HMODULE = ptr::null_mut();
    if GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN, wide.as_ptr(), &mut hmod) != FALSE {
        pinned_any = true;
    }
    if pinned_any {
        PINNED.store(true, Ordering::Release);
    } else {
        log::debug!("Failed to pin Windows.Graphics.Capture module via GetModuleHandleExW");
    }
}

unsafe fn get_activation_factory<T>(
    api: &WinRtApi,
    class_name: &str,
    iid: &GUID,
) -> io::Result<ComPtr<T>> {
    let wide: Vec<u16> = class_name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut header: HStringHeader = mem::zeroed();
    let mut hstr: HSTRING = ptr::null_mut();
    let hr = (api.windows_create_string_reference)(
        wide.as_ptr(),
        (wide.len() - 1) as UINT,
        &mut header,
        &mut hstr,
    );
    if hr != S_OK {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("WindowsCreateStringReference({class_name}) failed: {hr:#x}"),
        ));
    }
    let mut out: *mut c_void = ptr::null_mut();
    let hr = (api.ro_get_activation_factory)(hstr, iid, &mut out);
    if hr != S_OK || out.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("RoGetActivationFactory({class_name}) failed: {hr:#x}"),
        ));
    }
    if class_name.starts_with("Windows.Graphics.Capture.") {
        pin_graphics_capture_dll(out);
    }
    Ok(ComPtr(out as *mut T))
}

unsafe fn close_com_object(ptr: *mut IUnknown) {
    if ptr.is_null() {
        return;
    }
    let mut closable: *mut IClosable = ptr::null_mut();
    let hr = (*ptr).QueryInterface(
        &IID_ICLOSABLE,
        &mut closable as *mut *mut _ as *mut *mut c_void,
    );
    if hr == S_OK && !closable.is_null() {
        let closable = ComPtr(closable);
        let _ = ((*(*closable.0).lp_vtbl).close)(closable.0);
    }
}

unsafe fn close_and_release_frame(frame: ComPtr<IDirect3D11CaptureFrame>) {
    if !frame.is_null() {
        close_com_object(frame.0 as *mut IUnknown);
    }
    drop(frame);
}

unsafe fn output_is_hdr(output: *mut IDXGIOutput1) -> bool {
    if output.is_null() || super::hdr::UNAVAILABLE.load(Ordering::Relaxed) {
        return false;
    }
    let mut output6: *mut IDXGIOutput6 = ptr::null_mut();
    let hr = (*(output as *mut IUnknown)).QueryInterface(
        &IID_IDXGIOutput6,
        &mut output6 as *mut *mut _ as *mut *mut c_void,
    );
    if hr != S_OK || output6.is_null() {
        return false;
    }
    let output6 = ComPtr(output6);
    let mut desc: DXGI_OUTPUT_DESC1 = mem::zeroed();
    if (*output6.0).GetDesc1(&mut desc) != S_OK {
        return false;
    }
    desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
}

// --- Agile COM EventHandler for FrameArrived & Item::Closed ---

struct SignalState {
    frame_arrived: bool,
    closed: bool,
}

pub(crate) struct WgcCancelToken(Arc<WgcSignal>);

impl WgcCancelToken {
    pub(crate) fn cancel(&self) {
        self.0.mark_closed();
    }
}

struct WgcSignal {
    state: Mutex<SignalState>,
    cvar: Condvar,
}

impl WgcSignal {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(SignalState {
                frame_arrived: false,
                closed: false,
            }),
            cvar: Condvar::new(),
        })
    }

    fn mark_frame_arrived(&self) {
        let mut guard = match self.state.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.frame_arrived = true;
        self.cvar.notify_all();
    }

    fn mark_closed(&self) {
        let mut guard = match self.state.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.closed = true;
        self.cvar.notify_all();
    }

    fn is_closed(&self) -> bool {
        let guard = match self.state.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.closed
    }

    fn clear_frame_arrived(&self) -> bool {
        let mut guard = match self.state.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let closed = guard.closed;
        guard.frame_arrived = false;
        closed
    }

    /// Waits until either a frame arrives, the item closes, or `deadline` passes.
    /// Returns `Ok(true)` if a frame arrived, `Ok(false)` on timeout, or
    /// `Err(ConnectionReset)` if the capture item closed.
    fn wait_until(&self, deadline: Instant) -> io::Result<bool> {
        let mut guard = match self.state.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        loop {
            if guard.closed {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            if guard.frame_arrived {
                guard.frame_arrived = false;
                return Ok(true);
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(false);
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next_guard, wait_res) = match self.cvar.wait_timeout(guard, remaining) {
                Ok(res) => res,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard = next_guard;
            if guard.closed {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            if guard.frame_arrived {
                guard.frame_arrived = false;
                return Ok(true);
            }
            if wait_res.timed_out() {
                return Ok(false);
            }
        }
    }
}

#[allow(dead_code)]
#[repr(C)]
struct EventHandlerVtbl {
    query_interface: unsafe extern "system" fn(*mut EventHandler, REFIID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut EventHandler) -> ULONG,
    release: unsafe extern "system" fn(*mut EventHandler) -> ULONG,
    invoke: unsafe extern "system" fn(*mut EventHandler, *mut c_void, *mut c_void) -> HRESULT,
}

static EVENT_HANDLER_VTBL: EventHandlerVtbl = EventHandlerVtbl {
    query_interface: event_handler_qi,
    add_ref: event_handler_add_ref,
    release: event_handler_release,
    invoke: event_handler_invoke,
};

#[repr(C)]
struct EventHandler {
    #[allow(dead_code)]
    vtbl: *const EventHandlerVtbl,
    ref_count: AtomicU32,
    iid: GUID,
    signal: Arc<WgcSignal>,
    is_closed_event: bool,
}

impl EventHandler {
    fn new(iid: GUID, signal: Arc<WgcSignal>, is_closed_event: bool) -> ComPtr<EventHandler> {
        let boxed = Box::new(Self {
            vtbl: &EVENT_HANDLER_VTBL,
            ref_count: AtomicU32::new(1),
            iid,
            signal,
            is_closed_event,
        });
        ComPtr(Box::into_raw(boxed))
    }
}

unsafe extern "system" fn event_handler_qi(
    this: *mut EventHandler,
    riid: REFIID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    *ppv = ptr::null_mut();
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let req = &*riid;
    if guid_eq(req, &IID_IUNKNOWN)
        || guid_eq(req, &IID_IAGILEOBJECT)
        || guid_eq(req, &(*this).iid)
    {
        event_handler_add_ref(this);
        *ppv = this as *mut c_void;
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn event_handler_add_ref(this: *mut EventHandler) -> ULONG {
    if this.is_null() {
        return 0;
    }
    (*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn event_handler_release(this: *mut EventHandler) -> ULONG {
    if this.is_null() {
        return 0;
    }
    let prev = (*this).ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        drop(Box::from_raw(this));
    }
    prev.saturating_sub(1)
}

unsafe extern "system" fn event_handler_invoke(
    this: *mut EventHandler,
    _sender: *mut c_void,
    _args: *mut c_void,
) -> HRESULT {
    if !this.is_null() {
        if (*this).is_closed_event {
            (*this).signal.mark_closed();
        } else {
            (*this).signal.mark_frame_arrived();
        }
    }
    S_OK
}

// Guard that uninitializes WinRT if WgcCapturer::new fails partway.
struct RoInitGuard {
    api: WinRtApi,
    active: bool,
    thread_id: DWORD,
}

impl RoInitGuard {
    fn acquire(api: WinRtApi) -> io::Result<Self> {
        let hr = unsafe { (api.ro_initialize)(RO_INIT_MULTITHREADED) };
        let active = if hr == S_OK || hr == S_FALSE {
            true
        } else if hr == RPC_E_CHANGED_MODE {
            // Thread already initialized COM as STA; CreateFreeThreaded still works.
            false
        } else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("RoInitialize(MTA) failed: {hr:#x}"),
            ));
        };
        Ok(Self {
            api,
            active,
            thread_id: unsafe { GetCurrentThreadId() },
        })
    }

    fn into_parts(mut self) -> (WinRtApi, bool, DWORD) {
        let active = self.active;
        self.active = false;
        (self.api, active, self.thread_id)
    }
}

impl Drop for RoInitGuard {
    fn drop(&mut self) {
        if self.active && unsafe { GetCurrentThreadId() } == self.thread_id {
            unsafe { (self.api.ro_uninitialize)() };
            self.active = false;
        }
    }
}

struct HdrStateWatcher {
    device_name: [WCHAR; 32],
    factory: ComPtr<IDXGIFactory1>,
    last_checked: Instant,
}

pub struct WgcCapturer {
    // Field drop order is enforced explicitly in `Drop::drop` before releasing
    // COM/WinRT initialization.
    session: ComPtr<IGraphicsCaptureSession>,
    frame_pool: ComPtr<IDirect3D11CaptureFramePool>,
    item: ComPtr<IGraphicsCaptureItem>,
    winrt_device: ComPtr<IUnknown>,
    device: ComPtr<ID3D11Device>,
    context: ComPtr<ID3D11DeviceContext>,
    output_textures: [ComPtr<ID3D11Texture2D>; 2],
    output_slot: usize,
    output_desc: Option<(u32, u32, DXGI_FORMAT)>,
    output_tex_descs: Option<[D3D11_TEXTURE2D_DESC; 2]>,
    hdr_watch: Option<HdrStateWatcher>,
    frame_arrived_token: Option<EventRegistrationToken>,
    item_closed_token: Option<EventRegistrationToken>,
    _frame_arrived_handler: ComPtr<EventHandler>,
    _item_closed_handler: ComPtr<EventHandler>,
    signal: Arc<WgcSignal>,
    pool_size: SizeInt32,
    pixel_format: DXGI_FORMAT,
    expected_width: u32,
    expected_height: u32,
    received_first_frame: bool,
    api: WinRtApi,
    ro_initialized: bool,
    init_thread_id: DWORD,
}

impl WgcCapturer {
    pub fn new(
        device: *mut ID3D11Device,
        context: *mut ID3D11DeviceContext,
        output: *mut IDXGIOutput1,
        hmonitor: HMONITOR,
        width: usize,
        height: usize,
    ) -> io::Result<Self> {
        if device.is_null() || context.is_null() || hmonitor.is_null() || width == 0 || height == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "WGC requires valid D3D11 device, context, HMONITOR, and non-zero size",
            ));
        }
        if !is_default_interactive_desktop() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "WGC skipped on non-Default desktop (UAC/lockscreen/Session 0)",
            ));
        }

        let api = load_winrt_api()?;
        let ro_guard = RoInitGuard::acquire(api)?;

        unsafe {
            let statics: ComPtr<IGraphicsCaptureSessionStatics> = get_activation_factory(
                &api,
                "Windows.Graphics.Capture.GraphicsCaptureSession",
                &IID_IGRAPHICS_CAPTURE_SESSION_STATICS,
            )?;
            let mut supported: u8 = 0;
            let hr = ((*(*statics.0).lp_vtbl).is_supported)(statics.0, &mut supported);
            if hr != S_OK || supported == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("GraphicsCaptureSession::IsSupported returned false (hr={hr:#x})"),
                ));
            }

            let mut dxgi_dev: *mut IUnknown = ptr::null_mut();
            let hr = (*(device as *mut IUnknown)).QueryInterface(
                &IID_IDXGIDEVICE,
                &mut dxgi_dev as *mut *mut _ as *mut *mut c_void,
            );
            if hr != S_OK || dxgi_dev.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("QueryInterface(IDXGIDevice) failed: {hr:#x}"),
                ));
            }
            let dxgi_dev = ComPtr(dxgi_dev);

            let mut winrt_device: *mut IUnknown = ptr::null_mut();
            let hr = (api.create_d3d11_device_from_dxgi)(dxgi_dev.0, &mut winrt_device);
            if hr != S_OK || winrt_device.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("CreateDirect3D11DeviceFromDXGIDevice failed: {hr:#x}"),
                ));
            }
            let winrt_device = ComPtr(winrt_device);

            let interop: ComPtr<IGraphicsCaptureItemInterop> = get_activation_factory(
                &api,
                "Windows.Graphics.Capture.GraphicsCaptureItem",
                &IID_IGRAPHICS_CAPTURE_ITEM_INTEROP,
            )?;
            let mut item_ptr: *mut c_void = ptr::null_mut();
            let hr = ((*(*interop.0).lp_vtbl).create_for_monitor)(
                interop.0,
                hmonitor,
                &IID_IGRAPHICS_CAPTURE_ITEM,
                &mut item_ptr,
            );
            if hr != S_OK || item_ptr.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("CreateForMonitor failed: {hr:#x}"),
                ));
            }
            let item = ComPtr(item_ptr as *mut IGraphicsCaptureItem);

            let mut item_size = SizeInt32 {
                width: 0,
                height: 0,
            };
            let hr = ((*(*item.0).lp_vtbl).get_size)(item.0, &mut item_size);
            if hr != S_OK || item_size.width <= 0 || item_size.height <= 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "WGC item get_Size failed or returned invalid size: hr={hr:#x} ({}x{})",
                        item_size.width, item_size.height
                    ),
                ));
            }
            if item_size.width as usize != width || item_size.height as usize != height {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "WGC item size {}x{} does not match expected display size {}x{}",
                        item_size.width, item_size.height, width, height
                    ),
                ));
            }

            let mut hdr_watch = None;
            let pixel_format = if !output.is_null()
                && !super::hdr::UNAVAILABLE.load(Ordering::Relaxed)
            {
                let mut odesc: DXGI_OUTPUT_DESC = mem::zeroed();
                if (*output).GetDesc(&mut odesc) == S_OK {
                    let (factory, output6) = super::hdr::enumerate_output6(&odesc.DeviceName);
                    let is_hdr = super::hdr::output_is_hdr(output6.0)
                        .unwrap_or_else(|| output_is_hdr(output));
                    hdr_watch = Some(HdrStateWatcher {
                        device_name: odesc.DeviceName,
                        factory,
                        last_checked: Instant::now(),
                    });
                    if is_hdr {
                        DXGI_FORMAT_R16G16B16A16_FLOAT
                    } else {
                        DXGI_FORMAT_B8G8R8A8_UNORM
                    }
                } else if output_is_hdr(output) {
                    DXGI_FORMAT_R16G16B16A16_FLOAT
                } else {
                    DXGI_FORMAT_B8G8R8A8_UNORM
                }
            } else {
                DXGI_FORMAT_B8G8R8A8_UNORM
            };

            let pool_statics: ComPtr<IDirect3D11CaptureFramePoolStatics2> = get_activation_factory(
                &api,
                "Windows.Graphics.Capture.Direct3D11CaptureFramePool",
                &IID_IDIRECT3D11_CAPTURE_FRAME_POOL_STATICS2,
            )?;
            let mut frame_pool_ptr: *mut IDirect3D11CaptureFramePool = ptr::null_mut();
            let hr = ((*(*pool_statics.0).lp_vtbl).create_free_threaded)(
                pool_statics.0,
                winrt_device.0,
                pixel_format as i32,
                WGC_FRAME_POOL_BUFFERS,
                item_size,
                &mut frame_pool_ptr,
            );
            if hr != S_OK || frame_pool_ptr.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("CreateFreeThreaded failed: {hr:#x}"),
                ));
            }
            let frame_pool = ComPtr(frame_pool_ptr);

            let signal = WgcSignal::new();
            let frame_arrived_handler =
                EventHandler::new(IID_FRAME_ARRIVED_HANDLER, signal.clone(), false);
            let mut frame_token = EventRegistrationToken::default();
            let hr = ((*(*frame_pool.0).lp_vtbl).add_frame_arrived)(
                frame_pool.0,
                frame_arrived_handler.0,
                &mut frame_token,
            );
            if hr != S_OK {
                close_com_object(frame_pool.0 as *mut IUnknown);
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("add_FrameArrived failed: {hr:#x}"),
                ));
            }

            let item_closed_handler =
                EventHandler::new(IID_ITEM_CLOSED_HANDLER, signal.clone(), true);
            let mut closed_token = EventRegistrationToken::default();
            let hr_closed = ((*(*item.0).lp_vtbl).add_closed)(
                item.0,
                item_closed_handler.0,
                &mut closed_token,
            );
            let item_closed_token = if hr_closed == S_OK {
                Some(closed_token)
            } else {
                log::debug!("WGC add_Closed unavailable: hr={hr_closed:#x}");
                None
            };

            let mut session_ptr: *mut IGraphicsCaptureSession = ptr::null_mut();
            let hr = ((*(*frame_pool.0).lp_vtbl).create_capture_session)(
                frame_pool.0,
                item.0,
                &mut session_ptr,
            );
            if hr != S_OK || session_ptr.is_null() {
                let _ = ((*(*frame_pool.0).lp_vtbl).remove_frame_arrived)(frame_pool.0, frame_token);
                if let Some(tok) = item_closed_token {
                    let _ = ((*(*item.0).lp_vtbl).remove_closed)(item.0, tok);
                }
                close_com_object(frame_pool.0 as *mut IUnknown);
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("CreateCaptureSession failed: {hr:#x}"),
                ));
            }
            let session = ComPtr(session_ptr);

            // RustDesk transmits the cursor separately; disable OS cursor baking when available (Win10 2004+).
            Self::try_disable_cursor(session.0);
            // Hide yellow capture border when supported (Win11 / Build 20348+); silently skipped on Win10.
            Self::try_disable_border(session.0);

            let hr = ((*(*session.0).lp_vtbl).start_capture)(session.0);
            if hr != S_OK {
                close_com_object(session.0 as *mut IUnknown);
                let _ = ((*(*frame_pool.0).lp_vtbl).remove_frame_arrived)(frame_pool.0, frame_token);
                if let Some(tok) = item_closed_token {
                    let _ = ((*(*item.0).lp_vtbl).remove_closed)(item.0, tok);
                }
                close_com_object(frame_pool.0 as *mut IUnknown);
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("StartCapture failed: {hr:#x}"),
                ));
            }

            (*device).AddRef();
            (*context).AddRef();
            let (api, ro_initialized, init_thread_id) = ro_guard.into_parts();

            log::info!(
                "WGC capturer initialized: size={}x{}, pool={}x{}, format={}",
                width,
                height,
                item_size.width,
                item_size.height,
                pixel_format
            );

            Ok(Self {
                session,
                frame_pool,
                item,
                winrt_device,
                device: ComPtr(device),
                context: ComPtr(context),
                output_textures: [ComPtr(ptr::null_mut()), ComPtr(ptr::null_mut())],
                output_slot: 0,
                output_desc: None,
                output_tex_descs: None,
                hdr_watch,
                frame_arrived_token: Some(frame_token),
                item_closed_token,
                _frame_arrived_handler: frame_arrived_handler,
                _item_closed_handler: item_closed_handler,
                signal,
                pool_size: item_size,
                pixel_format,
                expected_width: width as u32,
                expected_height: height as u32,
                received_first_frame: false,
                api,
                ro_initialized,
                init_thread_id,
            })
        }
    }

    unsafe fn try_disable_cursor(session: *mut IGraphicsCaptureSession) {
        let mut s2: *mut IGraphicsCaptureSession2 = ptr::null_mut();
        let hr = (*(session as *mut IUnknown)).QueryInterface(
            &IID_IGRAPHICS_CAPTURE_SESSION2,
            &mut s2 as *mut *mut _ as *mut *mut c_void,
        );
        if hr == S_OK && !s2.is_null() {
            let s2 = ComPtr(s2);
            let hr_put = ((*(*s2.0).lp_vtbl).put_is_cursor_capture_enabled)(s2.0, 0);
            if hr_put != S_OK {
                log::debug!("WGC put_IsCursorCaptureEnabled(false) returned {hr_put:#x}");
            }
        }
    }

    unsafe fn try_disable_border(session: *mut IGraphicsCaptureSession) {
        let mut s3: *mut IGraphicsCaptureSession3 = ptr::null_mut();
        let hr = (*(session as *mut IUnknown)).QueryInterface(
            &IID_IGRAPHICS_CAPTURE_SESSION3,
            &mut s3 as *mut *mut _ as *mut *mut c_void,
        );
        if hr == S_OK && !s3.is_null() {
            let s3 = ComPtr(s3);
            let hr_put = ((*(*s3.0).lp_vtbl).put_is_border_required)(s3.0, 0);
            if hr_put != S_OK {
                log::debug!("WGC put_IsBorderRequired(false) returned {hr_put:#x}");
            }
        }
    }

    pub(crate) fn cancel_token(&self) -> WgcCancelToken {
        WgcCancelToken(self.signal.clone())
    }

    pub(crate) fn pixel_format(&self) -> DXGI_FORMAT {
        self.pixel_format
    }

    pub(crate) fn capture_size(&self) -> (u32, u32) {
        (self.pool_size.width.max(0) as u32, self.pool_size.height.max(0) as u32)
    }

    /// Switches an HDR FP16 frame pool back to SDR BGRA8 if HDR tone-mapping fails.
    pub fn fallback_to_sdr(&mut self) -> io::Result<()> {
        if self.pixel_format == DXGI_FORMAT_B8G8R8A8_UNORM {
            return Ok(());
        }
        unsafe {
            self.drain_and_discard_frames();
            self.clear_output_textures();
            let hr = ((*(*self.frame_pool.0).lp_vtbl).recreate)(
                self.frame_pool.0,
                self.winrt_device.0,
                DXGI_FORMAT_B8G8R8A8_UNORM as i32,
                WGC_FRAME_POOL_BUFFERS,
                self.pool_size,
            );
            if hr != S_OK {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("WGC Recreate(BGRA8) failed: {hr:#x}"),
                ));
            }
        }
        self.pixel_format = DXGI_FORMAT_B8G8R8A8_UNORM;
        // Disable live HDR-upgrade detection after explicitly downgrading to SDR
        // (e.g., when HDR tone-mapping failed on this GPU/monitor).
        self.hdr_watch = None;
        Ok(())
    }

    fn clear_output_textures(&mut self) {
        self.output_textures = [ComPtr(ptr::null_mut()), ComPtr(ptr::null_mut())];
        self.output_slot = 0;
        self.output_desc = None;
        self.output_tex_descs = None;
    }

    unsafe fn check_hdr_state_changed(&mut self) -> bool {
        let Some(ref mut watch) = self.hdr_watch else {
            return false;
        };
        if watch.last_checked.elapsed() < HDR_STATE_CHECK_INTERVAL {
            return false;
        }
        watch.last_checked = Instant::now();
        if !watch.factory.is_null() && (*watch.factory.0).IsCurrent() != FALSE {
            return false;
        }
        let (factory, output6) = super::hdr::enumerate_output6(&watch.device_name);
        if !factory.is_null() {
            watch.factory = factory;
        } else {
            watch.factory = ComPtr(ptr::null_mut());
        }
        if let Some(is_hdr) = super::hdr::output_is_hdr(output6.0) {
            let currently_hdr = self.pixel_format == DXGI_FORMAT_R16G16B16A16_FLOAT;
            if is_hdr != currently_hdr {
                log::info!(
                    "WGC detected live HDR state change ({currently_hdr} -> {is_hdr}); requesting capture refresh"
                );
                return true;
            }
        }
        false
    }

    unsafe fn check_device_removed(&self) -> io::Result<()> {
        let removed_hr = (*self.device.0).GetDeviceRemovedReason();
        if removed_hr != S_OK {
            log::warn!("WGC D3D11 device removed: hr={removed_hr:#x}");
            return Err(io::ErrorKind::ConnectionReset.into());
        }
        Ok(())
    }

    /// Lightweight non-blocking liveness probe that never waits, copies pixels,
    /// or consumes queued WGC frames.
    pub fn probe_health(&self) -> io::Result<()> {
        unsafe {
            self.check_device_removed()?;
        }
        if self.signal.is_closed() {
            log::info!("WGC capture item closed");
            return Err(io::ErrorKind::ConnectionReset.into());
        }
        Ok(())
    }

    /// Acquires the newest available WGC frame, copies it directly into a
    /// caller-supplied `ID3D11Texture2D` (used by `--wgc-helper` to copy straight
    /// into its shared ring without allocating intermediate helper VRAM textures),
    /// and immediately closes the WGC frame so DWM never stalls or leaks handles.
    ///
    /// Returns `io::ErrorKind::InvalidData` when display size, pixel format, or
    /// live HDR state changed (benign topology/mode transition), `WouldBlock` on
    /// timeout, or `ConnectionReset` on item close / device removal.
    pub(crate) fn acquire_frame_into(
        &mut self,
        timeout_ms: UINT,
        dest_tex: *mut ID3D11Texture2D,
        flush: bool,
    ) -> io::Result<D3D11_TEXTURE2D_DESC> {
        if dest_tex.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "WGC acquire_frame_into requires non-null destination texture",
            ));
        }
        unsafe {
            self.check_device_removed()?;
            if self.signal.is_closed() {
                log::info!("WGC capture item closed");
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            if self.check_hdr_state_changed() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "WGC display HDR state changed",
                ));
            }

            let wait_ms = if self.received_first_frame {
                timeout_ms as u64
            } else {
                (timeout_ms as u64).max(FIRST_FRAME_MIN_WAIT_MS)
            };
            let deadline = Instant::now() + Duration::from_millis(wait_ms);

            let frame = loop {
                if self.signal.clear_frame_arrived() {
                    return Err(io::ErrorKind::ConnectionReset.into());
                }
                if let Some(latest) = self.try_take_latest_frame()? {
                    break latest;
                }
                if !self.signal.wait_until(deadline)? {
                    self.check_device_removed()?;
                    if self.check_hdr_state_changed() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "WGC display HDR state changed",
                        ));
                    }
                    if let Some(latest) = self.try_take_latest_frame()? {
                        break latest;
                    }
                    return Err(io::ErrorKind::WouldBlock.into());
                }
            };

            let mut content_size = SizeInt32 {
                width: 0,
                height: 0,
            };
            let hr_size = ((*(*frame.0).lp_vtbl).get_content_size)(frame.0, &mut content_size);
            if hr_size != S_OK || content_size.width <= 0 || content_size.height <= 0 {
                close_and_release_frame(frame);
                self.check_device_removed()?;
                return Err(io::ErrorKind::WouldBlock.into());
            }

            if content_size != self.pool_size {
                close_and_release_frame(frame);
                log::info!(
                    "WGC content size changed: {}x{} -> {}x{}, requesting capture refresh",
                    self.expected_width,
                    self.expected_height,
                    content_size.width,
                    content_size.height
                );
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "WGC content size changed",
                ));
            }

            let mut surface_ptr: *mut IUnknown = ptr::null_mut();
            let hr_surf = ((*(*frame.0).lp_vtbl).get_surface)(frame.0, &mut surface_ptr);
            if hr_surf != S_OK || surface_ptr.is_null() {
                close_and_release_frame(frame);
                self.check_device_removed()?;
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("WGC get_Surface failed: {hr_surf:#x}"),
                ));
            }
            let surface = ComPtr(surface_ptr);

            let mut access_ptr: *mut IDirect3DDxgiInterfaceAccess = ptr::null_mut();
            let hr_qi = (*surface.0).QueryInterface(
                &IID_IDIRECT3D_DXGI_INTERFACE_ACCESS,
                &mut access_ptr as *mut *mut _ as *mut *mut c_void,
            );
            if hr_qi != S_OK || access_ptr.is_null() {
                drop(surface);
                close_and_release_frame(frame);
                self.check_device_removed()?;
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("WGC QueryInterface(IDirect3DDxgiInterfaceAccess) failed: {hr_qi:#x}"),
                ));
            }
            let access = ComPtr(access_ptr);

            let mut src_tex_ptr: *mut c_void = ptr::null_mut();
            let hr_tex = ((*(*access.0).lp_vtbl).get_interface)(
                access.0,
                &IID_ID3D11Texture2D,
                &mut src_tex_ptr,
            );
            if hr_tex != S_OK || src_tex_ptr.is_null() {
                drop(access);
                drop(surface);
                close_and_release_frame(frame);
                self.check_device_removed()?;
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("WGC GetInterface(ID3D11Texture2D) failed: {hr_tex:#x}"),
                ));
            }
            let src_tex = ComPtr(src_tex_ptr as *mut ID3D11Texture2D);

            let mut src_desc: D3D11_TEXTURE2D_DESC = mem::zeroed();
            (*src_tex.0).GetDesc(&mut src_desc);

            if content_size.width as u32 != self.expected_width
                || content_size.height as u32 != self.expected_height
                || src_desc.Width != self.expected_width
                || src_desc.Height != self.expected_height
                || src_desc.Format != self.pixel_format
            {
                drop(src_tex);
                drop(access);
                drop(surface);
                close_and_release_frame(frame);
                log::info!(
                    "WGC frame geometry/format mismatch: expected={}x{} fmt={}, content={}x{}, tex={}x{} fmt={}, requesting capture refresh",
                    self.expected_width,
                    self.expected_height,
                    self.pixel_format,
                    content_size.width,
                    content_size.height,
                    src_desc.Width,
                    src_desc.Height,
                    src_desc.Format
                );
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "WGC frame geometry or format changed",
                ));
            }

            (*self.context.0).CopyResource(dest_tex as *mut _, src_tex.0 as *mut _);
            if flush {
                (*self.context.0).Flush();
            }

            // Release every reference tied to the WGC swapchain slot before returning.
            drop(src_tex);
            drop(access);
            drop(surface);
            close_and_release_frame(frame);

            self.received_first_frame = true;
            Ok(src_desc)
        }
    }

    /// Acquires the newest available WGC frame, copies it into a persistent
    /// owned `ID3D11Texture2D`, and immediately closes the WGC frame so DWM
    /// never stalls or leaks handles.
    pub fn acquire_texture(
        &mut self,
        timeout_ms: UINT,
    ) -> io::Result<(*mut ID3D11Texture2D, D3D11_TEXTURE2D_DESC)> {
        unsafe {
            self.ensure_output_textures(
                self.expected_width,
                self.expected_height,
                self.pixel_format,
            )?;
            let slot = self.output_slot;
            let out_tex = self.output_textures[slot].0;
            match self.acquire_frame_into(timeout_ms, out_tex, true) {
                Ok(_) => {
                    self.output_slot = slot ^ 1;
                    let out_desc = match self.output_tex_descs {
                        Some(descs) => descs[slot],
                        None => {
                            let mut d: D3D11_TEXTURE2D_DESC = mem::zeroed();
                            (*out_tex).GetDesc(&mut d);
                            d
                        }
                    };
                    Ok((out_tex, out_desc))
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    Err(io::ErrorKind::ConnectionReset.into())
                }
                Err(e) => Err(e),
            }
        }
    }

    unsafe fn try_take_latest_frame(&self) -> io::Result<Option<ComPtr<IDirect3D11CaptureFrame>>> {
        const MAX_FRAME_DRAIN_ITERS: usize = 16;
        let mut latest: Option<ComPtr<IDirect3D11CaptureFrame>> = None;
        for _ in 0..MAX_FRAME_DRAIN_ITERS {
            let mut next_ptr: *mut IDirect3D11CaptureFrame = ptr::null_mut();
            let hr = ((*(*self.frame_pool.0).lp_vtbl).try_get_next_frame)(
                self.frame_pool.0,
                &mut next_ptr,
            );
            if hr != S_OK {
                if let Some(prev) = latest {
                    close_and_release_frame(prev);
                }
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    format!("WGC TryGetNextFrame failed: {hr:#x}"),
                ));
            }
            if next_ptr.is_null() {
                break;
            }
            if let Some(prev) = latest.replace(ComPtr(next_ptr)) {
                close_and_release_frame(prev);
            }
        }
        Ok(latest)
    }

    unsafe fn drain_and_discard_frames(&self) {
        if let Ok(Some(frame)) = self.try_take_latest_frame() {
            close_and_release_frame(frame);
        }
    }

    unsafe fn ensure_output_textures(
        &mut self,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
    ) -> io::Result<()> {
        if !self.output_textures[0].is_null()
            && !self.output_textures[1].is_null()
            && self.output_desc == Some((width, height, format))
        {
            return Ok(());
        }
        let mut created: [ComPtr<ID3D11Texture2D>; 2] =
            [ComPtr(ptr::null_mut()), ComPtr(ptr::null_mut())];
        for slot in created.iter_mut() {
            let mut desc = D3D11_TEXTURE2D_DESC {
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
            let mut tex: *mut ID3D11Texture2D = ptr::null_mut();
            let mut hr = (*self.device.0).CreateTexture2D(&desc, ptr::null(), &mut tex);
            if hr != S_OK || tex.is_null() {
                log::warn!(
                    "WGC CreateTexture2D({width}x{height}, fmt={format}) with MISC_SHARED failed (hr={hr:#x}); falling back to non-shared texture"
                );
                desc.MiscFlags = 0;
                tex = ptr::null_mut();
                hr = (*self.device.0).CreateTexture2D(&desc, ptr::null(), &mut tex);
            }
            if hr != S_OK || tex.is_null() {
                self.check_device_removed()?;
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("WGC CreateTexture2D({width}x{height}, fmt={format}) failed: {hr:#x}"),
                ));
            }
            *slot = ComPtr(tex);
        }
        let mut actual_descs: [D3D11_TEXTURE2D_DESC; 2] = [mem::zeroed(), mem::zeroed()];
        (*created[0].0).GetDesc(&mut actual_descs[0]);
        (*created[1].0).GetDesc(&mut actual_descs[1]);
        self.output_textures = created;
        self.output_slot = 0;
        self.output_desc = Some((width, height, format));
        self.output_tex_descs = Some(actual_descs);
        Ok(())
    }
}

impl Drop for WgcCapturer {
    fn drop(&mut self) {
        unsafe {
            self.signal.mark_closed();
            if !self.session.is_null() {
                close_com_object(self.session.0 as *mut IUnknown);
                self.session = ComPtr(ptr::null_mut());
            }
            if !self.frame_pool.is_null() {
                if let Some(token) = self.frame_arrived_token.take() {
                    let _ =
                        ((*(*self.frame_pool.0).lp_vtbl).remove_frame_arrived)(self.frame_pool.0, token);
                }
                self.drain_and_discard_frames();
                close_com_object(self.frame_pool.0 as *mut IUnknown);
                self.frame_pool = ComPtr(ptr::null_mut());
            }
            if !self.item.is_null() {
                if let Some(token) = self.item_closed_token.take() {
                    let _ = ((*(*self.item.0).lp_vtbl).remove_closed)(self.item.0, token);
                }
                self.item = ComPtr(ptr::null_mut());
            }
            self.clear_output_textures();
            self.hdr_watch = None;
            self.winrt_device = ComPtr(ptr::null_mut());
            self.context = ComPtr(ptr::null_mut());
            self.device = ComPtr(ptr::null_mut());
            self._frame_arrived_handler = ComPtr(ptr::null_mut());
            self._item_closed_handler = ComPtr(ptr::null_mut());
            if self.ro_initialized && GetCurrentThreadId() == self.init_thread_id {
                (self.api.ro_uninitialize)();
                self.ro_initialized = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_preference_parsing() {
        assert_eq!(
            CaptureBackendPreference::parse("wgc"),
            CaptureBackendPreference::Wgc
        );
        assert_eq!(
            CaptureBackendPreference::parse("DXGI"),
            CaptureBackendPreference::Dxgi
        );
        assert_eq!(
            CaptureBackendPreference::parse(" gdi "),
            CaptureBackendPreference::Gdi
        );
        assert_eq!(
            CaptureBackendPreference::parse("auto"),
            CaptureBackendPreference::Auto
        );
        assert_eq!(
            CaptureBackendPreference::parse(""),
            CaptureBackendPreference::Auto
        );
        assert!(CaptureBackendPreference::Auto.should_try_wgc());
        assert!(CaptureBackendPreference::Wgc.should_try_wgc());
        assert!(!CaptureBackendPreference::Dxgi.should_try_wgc());
        assert!(!CaptureBackendPreference::Gdi.should_try_wgc());
    }

    #[test]
    fn winrt_struct_abi_sizes() {
        assert_eq!(mem::size_of::<SizeInt32>(), 8);
        assert_eq!(mem::size_of::<EventRegistrationToken>(), 8);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(mem::size_of::<HStringHeader>(), 24);
        #[cfg(target_pointer_width = "32")]
        assert_eq!(mem::size_of::<HStringHeader>(), 20);
    }

    #[test]
    fn event_handler_com_refcount_and_signal() {
        let signal = WgcSignal::new();
        let handler = EventHandler::new(IID_FRAME_ARRIVED_HANDLER, signal.clone(), false);
        unsafe {
            let mut queried: *mut c_void = ptr::null_mut();
            assert_eq!(
                event_handler_qi(handler.0, &IID_IAGILEOBJECT, &mut queried),
                S_OK
            );
            assert_eq!(queried, handler.0 as *mut c_void);
            assert_eq!(event_handler_release(queried as *mut EventHandler), 1);

            let mut bad: *mut c_void = ptr::null_mut();
            assert_eq!(
                event_handler_qi(handler.0, &IID_ITEM_CLOSED_HANDLER, &mut bad),
                E_NOINTERFACE
            );
            assert!(bad.is_null());

            assert_eq!(
                event_handler_invoke(handler.0, ptr::null_mut(), ptr::null_mut()),
                S_OK
            );
        }
        assert!(signal.wait_until(Instant::now() + Duration::from_millis(10)).unwrap());
        drop(handler);
    }
}
