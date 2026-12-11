use std::{io, mem, ptr, slice};
pub mod gdi;
pub use gdi::CapturerGDI;
pub mod hdr;
pub mod mag;
pub mod wgc;
pub mod wgc_ipc;

pub fn run_wgc_helper(args: &[String]) -> i32 {
    wgc_ipc::run_wgc_helper(args)
}

use winapi::{
    shared::{
        dxgi::*,
        dxgi1_2::*,
        dxgi1_6::*,
        dxgiformat::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT},
        dxgitype::*,
        minwindef::{DWORD, FALSE, TRUE, UINT},
        ntdef::LONG,
        windef::{HMONITOR, RECT},
        winerror::*,
    },
    um::{
        d3d11::*, d3dcommon::D3D_DRIVER_TYPE_UNKNOWN, unknwnbase::IUnknown, wingdi::*,
        winnt::HRESULT, winuser::*,
    },
};

use crate::RotationMode::*;

use crate::{AdapterDevice, Frame, PixelBuffer};
use std::ffi::c_void;

pub struct ComPtr<T>(*mut T);
impl<T> ComPtr<T> {
    fn is_null(&self) -> bool {
        self.0.is_null()
    }
}
impl<T> Drop for ComPtr<T> {
    fn drop(&mut self) {
        unsafe {
            if !self.is_null() {
                (*(self.0 as *mut IUnknown)).Release();
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum FrameState {
    Idle,
    Acquired,
    Mapped,
}

enum ActiveWgc {
    InProcess(wgc::WgcCapturer),
    Ipc(wgc_ipc::WgcIpcCapturer),
}

impl ActiveWgc {
    fn acquire_texture(
        &mut self,
        timeout_ms: UINT,
    ) -> io::Result<(*mut ID3D11Texture2D, D3D11_TEXTURE2D_DESC)> {
        match self {
            ActiveWgc::InProcess(c) => c.acquire_texture(timeout_ms),
            ActiveWgc::Ipc(c) => c.acquire_texture(timeout_ms),
        }
    }

    fn fallback_to_sdr(&mut self) -> io::Result<()> {
        match self {
            ActiveWgc::InProcess(c) => c.fallback_to_sdr(),
            ActiveWgc::Ipc(c) => c.fallback_to_sdr(),
        }
    }

    fn probe_health(&mut self) -> io::Result<()> {
        match self {
            ActiveWgc::InProcess(c) => c.probe_health(),
            ActiveWgc::Ipc(c) => c.probe_health(),
        }
    }

    fn release_acquired_slot(&mut self) -> io::Result<()> {
        match self {
            ActiveWgc::InProcess(_) => Ok(()),
            ActiveWgc::Ipc(c) => c.release_acquired_slot(),
        }
    }
}

pub struct Capturer {
    device: ComPtr<ID3D11Device>,
    display: Display,
    context: ComPtr<ID3D11DeviceContext>,
    duplication: ComPtr<IDXGIOutputDuplication>,
    wgc: Option<ActiveWgc>,
    fastlane: bool,
    surface: ComPtr<IDXGISurface>,
    staging_texture: ComPtr<ID3D11Texture2D>,
    staging_surface: ComPtr<IDXGISurface>,
    staging_desc: Option<(u32, u32, DXGI_FORMAT)>,
    texture: ComPtr<ID3D11Texture2D>,
    width: usize,
    height: usize,
    rotated: Vec<u8>,
    gdi_capturer: Option<CapturerGDI>,
    gdi_buffer: Vec<u8>,
    saved_raw_data: Vec<u8>, // for faster compare and copy
    output_texture: bool,
    adapter_desc1: DXGI_ADAPTER_DESC1,
    rotate: Rotate,
    frame_state: FrameState,
    hdr: Option<hdr::HdrToSdr>,
}

impl Capturer {
    unsafe fn create_d3d11_device(
        adapter: *mut IDXGIAdapter1,
        device: &mut *mut ID3D11Device,
        context: &mut *mut ID3D11DeviceContext,
    ) -> HRESULT {
        // BGRA_SUPPORT is required by WGC/WinRT interop and Direct2D;
        // VIDEO_SUPPORT avoids D3D11VA/NVENC/AMF failures on some drivers.
        let flag_candidates = [
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            0,
        ];
        let mut last_hr = E_FAIL;
        for flags in flag_candidates {
            *device = ptr::null_mut();
            *context = ptr::null_mut();
            last_hr = D3D11CreateDevice(
                adapter as *mut _,
                D3D_DRIVER_TYPE_UNKNOWN,
                ptr::null_mut(), // No software rasterizer.
                flags,
                ptr::null_mut(), // Feature levels.
                0,               // Feature levels' length.
                D3D11_SDK_VERSION,
                device,
                ptr::null_mut(),
                context,
            );
            if last_hr == S_OK && !(*device).is_null() && !(*context).is_null() {
                return S_OK;
            }
        }
        last_hr
    }

    pub fn new(display: Display) -> io::Result<Capturer> {
        let mut device = ptr::null_mut();
        let mut context = ptr::null_mut();
        let mut duplication = ptr::null_mut();
        let mut wgc_capturer = None;
        let mut desc: DXGI_OUTDUPL_DESC = unsafe { mem::zeroed() };
        let mut adapter_desc1: DXGI_ADAPTER_DESC1 = unsafe { mem::zeroed() };
        let mut gdi_capturer = None;

        let backend_pref = wgc::CaptureBackendPreference::from_env();
        let force_gdi = display.gdi
            || backend_pref == wgc::CaptureBackendPreference::Gdi
            || !crate::codec::enable_directx_capture();

        let mut res = if force_gdi {
            wrap_hresult(1)
        } else {
            let res = wrap_hresult(unsafe {
                Self::create_d3d11_device(display.adapter.0, &mut device, &mut context)
            });
            if res.is_ok() {
                unsafe {
                    wgc::enable_multithread_protected(device);
                }
                wrap_hresult(unsafe { (*display.adapter.0).GetDesc1(&mut adapter_desc1) })
            } else {
                res
            }
        };
        let device = ComPtr(device);
        let context = ComPtr(context);

        if res.is_err() {
            gdi_capturer = display.create_gdi();
            println!("Fallback to GDI");
            if gdi_capturer.is_some() {
                res = Ok(());
            }
        } else {
            if backend_pref.should_try_wgc() {
                let cap_w = display.width().max(0) as usize;
                let cap_h = display.height().max(0) as usize;
                if wgc_ipc::is_current_process_system() {
                    // WGC cannot activate under `NT AUTHORITY\SYSTEM`; skip in-process
                    // WinRT initialization (which loads/unloads `GraphicsCapture.dll`
                    // inside `--server` on every capture start) and go straight to the
                    // user-session `--wgc-helper` on the interactive `"Default"` desktop.
                    if wgc::is_default_interactive_desktop() {
                        let disp_name = String::from_utf16_lossy(display.name());
                        let luid = (
                            adapter_desc1.AdapterLuid.LowPart,
                            adapter_desc1.AdapterLuid.HighPart,
                        );
                        let allow_hdr =
                            !hdr::UNAVAILABLE.load(std::sync::atomic::Ordering::Relaxed);
                        match wgc_ipc::WgcIpcCapturer::new(
                            device.0,
                            context.0,
                            luid,
                            &disp_name,
                            cap_w as u32,
                            cap_h as u32,
                            allow_hdr,
                        ) {
                            Ok(ipc_cap) => {
                                wgc_capturer = Some(ActiveWgc::Ipc(ipc_cap));
                            }
                            Err(ipc_err) => {
                                hbb_common::log::info!(
                                    "WGC capture unavailable (user-helper: {ipc_err}), falling back to DXGI/GDI"
                                );
                            }
                        }
                    } else {
                        hbb_common::log::info!(
                            "WGC capture skipped on non-Default desktop, falling back to DXGI/GDI"
                        );
                    }
                } else {
                    match wgc::WgcCapturer::new(
                        device.0,
                        context.0,
                        display.inner.0,
                        display.hmonitor(),
                        cap_w,
                        cap_h,
                    ) {
                        Ok(cap) => {
                            wgc_capturer = Some(ActiveWgc::InProcess(cap));
                        }
                        Err(err) => {
                            hbb_common::log::info!(
                                "WGC capture unavailable ({err}), falling back to DXGI/GDI"
                            );
                        }
                    }
                }
            }

            if wgc_capturer.is_none() {
                res = wrap_hresult(unsafe {
                    let hres = Self::duplicate_output(&display, device.0, &mut duplication);
                    if hres != S_OK {
                        gdi_capturer = display.create_gdi();
                        println!("Fallback to GDI");
                        if gdi_capturer.is_some() {
                            S_OK
                        } else {
                            hres
                        }
                    } else {
                        hres
                    }
                });
            }
        }

        res?;

        if !duplication.is_null() {
            unsafe {
                (*duplication).GetDesc(&mut desc);
            }
        }
        let rotate = if !duplication.is_null() {
            Self::create_rotations(device.0, context.0, &display)
        } else {
            Rotate {
                video_context: ComPtr(ptr::null_mut()),
                video_device: ComPtr(ptr::null_mut()),
                video_processor_enum: ComPtr(ptr::null_mut()),
                video_processor: ComPtr(ptr::null_mut()),
                texture: ComPtr(ptr::null_mut()),
                texture_desc: None,
            }
        };

        Ok(Capturer {
            device,
            context,
            duplication: ComPtr(duplication),
            wgc: wgc_capturer,
            fastlane: desc.DesktopImageInSystemMemory == TRUE
                && desc.ModeDesc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT,
            surface: ComPtr(ptr::null_mut()),
            staging_texture: ComPtr(ptr::null_mut()),
            staging_surface: ComPtr(ptr::null_mut()),
            staging_desc: None,
            texture: ComPtr(ptr::null_mut()),
            width: display.width().max(0) as usize,
            height: display.height().max(0) as usize,
            display,
            rotated: Vec::new(),
            gdi_capturer,
            gdi_buffer: Vec::new(),
            saved_raw_data: Vec::new(),
            output_texture: false,
            adapter_desc1,
            rotate,
            frame_state: FrameState::Idle,
            hdr: None,
        })
    }

    // Asks for the float desktop that HDR mode composes so it can be tone-mapped;
    // the legacy call would hand back DXGI's clipped BGRA8 conversion instead.
    // Only where IDXGIOutput6 (Windows 10 1703) exists, since that is what later
    // tells an HDR desktop from a WCG one; Microsoft's duplication sample gates
    // the float request the same way.
    unsafe fn duplicate_output(
        display: &Display,
        device: *mut ID3D11Device,
        duplication: &mut *mut IDXGIOutputDuplication,
    ) -> HRESULT {
        if !hdr::UNAVAILABLE.load(std::sync::atomic::Ordering::Relaxed) {
            let mut output6: *mut IDXGIOutput6 = ptr::null_mut();
            (*display.inner.0).QueryInterface(
                &IID_IDXGIOutput6,
                &mut output6 as *mut *mut _ as *mut *mut _,
            );
            if !output6.is_null() {
                let output6 = ComPtr(output6);
                let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];
                let hres = (*output6.0).DuplicateOutput1(
                    device as *mut _,
                    0,
                    formats.len() as UINT,
                    formats.as_ptr(),
                    duplication,
                );
                if hres == S_OK {
                    return hres;
                }
                hbb_common::log::warn!(
                    "HDR DuplicateOutput1 failed: hr={:#x}, fallback=DuplicateOutput",
                    hres as u32
                );
            }
        }
        (*display.inner.0).DuplicateOutput(device as *mut _, duplication)
    }

    unsafe fn tonemap(
        &mut self,
        source: *mut ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        cache_srv: bool,
        flush_for_shared: bool,
    ) -> io::Result<*mut ID3D11Texture2D> {
        if self.hdr.is_none() {
            match hdr::HdrToSdr::new(
                self.device.0,
                self.context.0,
                self.display.inner.0,
                &self.display.desc.DeviceName,
            ) {
                Ok(hdr) => self.hdr = Some(hdr),
                Err(err) => return self.abandon_tonemap(err),
            }
        }
        let converted = match self.hdr.as_mut() {
            Some(hdr) => hdr.convert(source, desc, cache_srv, flush_for_shared),
            None => Err(io::Error::new(io::ErrorKind::Other, "no tone-map")),
        };
        match converted {
            Ok(texture) => Ok(texture),
            Err(err) => self.abandon_tonemap(err),
        }
    }

    // Drops the tone-map and re-duplicates the output the legacy way (or switches
    // WGC back to BGRA8), so capture hands over clipped BGRA8 (the pre-HDR behaviour).
    // If recovery fails, switch to GDI before returning. The caller sees WouldBlock and asks again.
    unsafe fn abandon_tonemap<T>(&mut self, err: io::Error) -> io::Result<T> {
        if hdr::is_permanent(&err) {
            hdr::UNAVAILABLE.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        hbb_common::log::error!("HDR tone-map failed, switching back to SDR: {err}");
        self.hdr = None;
        if let Err(release_err) = self.release_frame() {
            hbb_common::log::warn!("Frame cleanup failed while disabling HDR: {release_err}");
        }
        if let Some(wgc) = self.wgc.as_mut() {
            if let Err(wgc_err) = wgc.fallback_to_sdr() {
                if self.set_gdi() {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                return Err(wgc_err);
            }
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.duplication = ComPtr(ptr::null_mut());
        let mut duplication = ptr::null_mut();
        let result = wrap_hresult(
            (*self.display.inner.0).DuplicateOutput(self.device.0 as *mut _, &mut duplication),
        );
        if let Err(err) = result {
            if self.set_gdi() {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            return Err(err);
        }
        self.duplication = ComPtr(duplication);
        let mut desc: DXGI_OUTDUPL_DESC = mem::zeroed();
        (*duplication).GetDesc(&mut desc);
        self.fastlane = desc.DesktopImageInSystemMemory == TRUE;
        Err(io::ErrorKind::WouldBlock.into())
    }

    fn create_rotations(
        device: *mut ID3D11Device,
        context: *mut ID3D11DeviceContext,
        display: &Display,
    ) -> Rotate {
        let mut video_context: *mut ID3D11VideoContext = ptr::null_mut();
        let mut video_device: *mut ID3D11VideoDevice = ptr::null_mut();
        let mut video_processor_enum: *mut ID3D11VideoProcessorEnumerator = ptr::null_mut();
        let mut video_processor: *mut ID3D11VideoProcessor = ptr::null_mut();
        let processor_rotation = match display.rotation() {
            DXGI_MODE_ROTATION_ROTATE90 => Some(D3D11_VIDEO_PROCESSOR_ROTATION_90),
            DXGI_MODE_ROTATION_ROTATE180 => Some(D3D11_VIDEO_PROCESSOR_ROTATION_180),
            DXGI_MODE_ROTATION_ROTATE270 => Some(D3D11_VIDEO_PROCESSOR_ROTATION_270),
            _ => None,
        };
        if let Some(processor_rotation) = processor_rotation {
            println!("create rotations");
            if !device.is_null() && !context.is_null() {
                unsafe {
                    (*context).QueryInterface(
                        &IID_ID3D11VideoContext,
                        &mut video_context as *mut *mut _ as *mut *mut _,
                    );
                    if !video_context.is_null() {
                        (*device).QueryInterface(
                            &IID_ID3D11VideoDevice,
                            &mut video_device as *mut *mut _ as *mut *mut _,
                        );
                        if !video_device.is_null() {
                            let (input_width, input_height) = match display.rotation() {
                                DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270 => {
                                    (display.height(), display.width())
                                }
                                _ => (display.width(), display.height()),
                            };
                            let (output_width, output_height) = (display.width(), display.height());
                            let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                                InputFrameRate: DXGI_RATIONAL {
                                    Numerator: 30,
                                    Denominator: 1,
                                },
                                InputWidth: input_width as _,
                                InputHeight: input_height as _,
                                OutputFrameRate: DXGI_RATIONAL {
                                    Numerator: 30,
                                    Denominator: 1,
                                },
                                OutputWidth: output_width as _,
                                OutputHeight: output_height as _,
                                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                            };
                            (*video_device).CreateVideoProcessorEnumerator(
                                &content_desc,
                                &mut video_processor_enum,
                            );
                            if !video_processor_enum.is_null() {
                                let mut caps: D3D11_VIDEO_PROCESSOR_CAPS = mem::zeroed();
                                if S_OK == (*video_processor_enum).GetVideoProcessorCaps(&mut caps)
                                {
                                    if caps.FeatureCaps
                                        & D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION
                                        != 0
                                    {
                                        (*video_device).CreateVideoProcessor(
                                            video_processor_enum,
                                            0,
                                            &mut video_processor,
                                        );
                                        if !video_processor.is_null() {
                                            (*video_context).VideoProcessorSetStreamRotation(
                                                video_processor,
                                                0,
                                                TRUE,
                                                processor_rotation,
                                            );
                                            (*video_context)
                                                .VideoProcessorSetStreamAutoProcessingMode(
                                                    video_processor,
                                                    0,
                                                    FALSE,
                                                );
                                            (*video_context).VideoProcessorSetStreamFrameFormat(
                                                video_processor,
                                                0,
                                                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                                            );
                                            (*video_context).VideoProcessorSetStreamSourceRect(
                                                video_processor,
                                                0,
                                                TRUE,
                                                &RECT {
                                                    left: 0,
                                                    top: 0,
                                                    right: input_width as _,
                                                    bottom: input_height as _,
                                                },
                                            );
                                            (*video_context).VideoProcessorSetStreamDestRect(
                                                video_processor,
                                                0,
                                                TRUE,
                                                &RECT {
                                                    left: 0,
                                                    top: 0,
                                                    right: output_width as _,
                                                    bottom: output_height as _,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let video_context = ComPtr(video_context);
        let video_device = ComPtr(video_device);
        let video_processor_enum = ComPtr(video_processor_enum);
        let video_processor = ComPtr(video_processor);
        let rotated_texture = ComPtr(ptr::null_mut());
        Rotate {
            video_context,
            video_device,
            video_processor_enum,
            video_processor,
            texture: rotated_texture,
            texture_desc: None,
        }
    }

    pub fn is_gdi(&self) -> bool {
        self.gdi_capturer.is_some()
    }

    pub fn is_wgc_healthy(&mut self) -> bool {
        if self.is_gdi() {
            return false;
        }
        match self.wgc.as_mut() {
            Some(wgc) => wgc.probe_health().is_ok(),
            None => false,
        }
    }

    fn clear_rotate(&mut self) {
        self.rotate = Rotate {
            video_context: ComPtr(ptr::null_mut()),
            video_device: ComPtr(ptr::null_mut()),
            video_processor_enum: ComPtr(ptr::null_mut()),
            video_processor: ComPtr(ptr::null_mut()),
            texture: ComPtr(ptr::null_mut()),
            texture_desc: None,
        };
    }

    fn flush_d3d_context(&self) {
        unsafe {
            if !self.context.is_null() {
                (*self.context.0).ClearState();
                (*self.context.0).Flush();
            }
        }
    }

    pub fn should_retry_wgc_after_gdi(&self) -> bool {
        if !self.is_gdi() || self.display.gdi || self.device.is_null() {
            return false;
        }
        if !wgc::CaptureBackendPreference::from_env().should_try_wgc() {
            return false;
        }
        if !wgc::is_default_interactive_desktop() {
            return false;
        }
        let disp_name = String::from_utf16_lossy(self.display.name());
        wgc_ipc::wgc_ipc_cooldown_expired_and_ready(&disp_name)
    }

    pub fn set_gdi(&mut self) -> bool {
        let gdi = self.display.create_gdi();
        if gdi.is_some() {
            let _ = self.release_frame();
            self.hdr = None;
            self.clear_rotate();
            self.staging_surface = ComPtr(ptr::null_mut());
            self.staging_texture = ComPtr(ptr::null_mut());
            self.staging_desc = None;
            self.surface = ComPtr(ptr::null_mut());
            self.texture = ComPtr(ptr::null_mut());
            self.duplication = ComPtr(ptr::null_mut());
            if let Some(ActiveWgc::Ipc(ref mut ipc)) = self.wgc {
                ipc.note_gdi_fallback();
            }
            self.wgc = None;
            self.flush_d3d_context();
            self.gdi_capturer = gdi;
        }
        self.is_gdi()
    }

    pub fn cancel_gdi(&mut self) {
        if self.duplication.is_null() && self.wgc.is_none() {
            return;
        }
        self.gdi_buffer = Vec::new();
        self.gdi_capturer.take();
    }

    #[cfg(feature = "vram")]
    pub fn set_output_texture(&mut self, texture: bool) {
        self.output_texture = texture;
    }

    /// Probe duplication access without copying or mapping desktop pixels.
    pub fn probe_frame(&mut self) -> io::Result<()> {
        const NO_WAIT: UINT = 0;
        if self.is_gdi() {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        }
        if self.wgc.is_some() {
            self.release_frame()?;
            return self
                .wgc
                .as_mut()
                .ok_or_else(|| io::Error::from(io::ErrorKind::AddrNotAvailable))?
                .probe_health();
        }
        if self.duplication.is_null() {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        }
        // Release just before acquiring again to avoid redundant DXGI copies between polls.
        self.release_frame()?;
        let mut info = mem::MaybeUninit::<DXGI_OUTDUPL_FRAME_INFO>::uninit();
        let mut frame = ptr::null_mut();
        wrap_hresult(unsafe {
            (*self.duplication.0).AcquireNextFrame(NO_WAIT, info.as_mut_ptr(), &mut frame)
        })?;
        self.frame_state = FrameState::Acquired;
        drop(ComPtr(frame));
        Ok(())
    }

    unsafe fn load_frame(&mut self, timeout: UINT) -> io::Result<(*const u8, i32)> {
        if self.duplication.0.is_null() {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        }
        let mut frame = ptr::null_mut();
        #[allow(invalid_value)]
        let mut info = mem::MaybeUninit::uninit().assume_init();

        wrap_hresult((*self.duplication.0).AcquireNextFrame(timeout, &mut info, &mut frame))?;
        self.frame_state = FrameState::Acquired;
        let frame = ComPtr(frame);

        if *info.LastPresentTime.QuadPart() == 0 {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }

        #[allow(invalid_value)]
        let mut rect = mem::MaybeUninit::uninit().assume_init();
        if self.fastlane {
            wrap_hresult((*self.duplication.0).MapDesktopSurface(&mut rect))?;
            self.frame_state = FrameState::Mapped;
        } else {
            self.surface = ComPtr(self.ohgodwhat(frame.0)?);
            wrap_hresult((*self.surface.0).Map(&mut rect, DXGI_MAP_READ))?;
            self.frame_state = FrameState::Mapped;
        }
        Ok((rect.pBits, rect.Pitch))
    }

    unsafe fn copy_to_staging_surface(
        &mut self,
        source: *mut ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
    ) -> io::Result<*mut IDXGISurface> {
        let key = (desc.Width, desc.Height, desc.Format);
        if self.staging_texture.is_null()
            || self.staging_surface.is_null()
            || self.staging_desc != Some(key)
        {
            let mut staging_desc = *desc;
            staging_desc.Usage = D3D11_USAGE_STAGING;
            staging_desc.BindFlags = 0;
            staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            staging_desc.MiscFlags = 0;

            let mut readable: *mut ID3D11Texture2D = ptr::null_mut();
            wrap_hresult((*self.device.0).CreateTexture2D(
                &staging_desc,
                ptr::null(),
                &mut readable,
            ))?;
            if readable.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    "CreateTexture2D returned null staging texture",
                ));
            }
            let readable = ComPtr(readable);
            (*readable.0).SetEvictionPriority(DXGI_RESOURCE_PRIORITY_MAXIMUM);

            let mut surface: *mut IDXGISurface = ptr::null_mut();
            wrap_hresult((*readable.0).QueryInterface(
                &IID_IDXGISurface,
                &mut surface as *mut *mut _ as *mut *mut _,
            ))?;
            if surface.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    "QueryInterface(IDXGISurface) returned null",
                ));
            }
            self.staging_surface = ComPtr(surface);
            self.staging_texture = readable;
            self.staging_desc = Some(key);
        }

        (*self.context.0).CopyResource(self.staging_texture.0 as *mut _, source as *mut _);
        (*self.staging_surface.0).AddRef();
        Ok(self.staging_surface.0)
    }

    // copy from GPU memory to system memory
    unsafe fn ohgodwhat(&mut self, frame: *mut IDXGIResource) -> io::Result<*mut IDXGISurface> {
        let mut texture: *mut ID3D11Texture2D = ptr::null_mut();
        wrap_hresult((*frame).QueryInterface(
            &IID_ID3D11Texture2D,
            &mut texture as *mut *mut _ as *mut *mut _,
        ))?;
        if texture.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "QueryInterface(ID3D11Texture2D) returned null",
            ));
        }
        let texture = ComPtr(texture);

        let mut texture_desc: D3D11_TEXTURE2D_DESC = mem::zeroed();
        (*texture.0).GetDesc(&mut texture_desc);

        let mut source = texture.0;
        if texture_desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
            source = self.tonemap(texture.0, &texture_desc, false, false)?;
            (*source).GetDesc(&mut texture_desc);
        }

        self.copy_to_staging_surface(source, &texture_desc)
    }

    pub fn frame<'a>(&'a mut self, timeout: UINT) -> io::Result<Frame<'a>> {
        if self.output_texture {
            Ok(Frame::Texture(self.get_texture(timeout)?))
        } else {
            let width = self.width;
            let height = self.height;
            Ok(Frame::PixelBuffer(PixelBuffer::with_BGRA(
                self.get_pixelbuffer(timeout)?,
                width,
                height,
            )))
        }
    }

    fn get_pixelbuffer<'a>(&'a mut self, timeout: UINT) -> io::Result<&'a [u8]> {
        unsafe {
            // Release last frame.
            // No error checking needed because we don't care.
            // None of the errors crash anyway.
            let result = {
                if let Some(gdi_capturer) = &self.gdi_capturer {
                    match gdi_capturer.frame(&mut self.gdi_buffer) {
                        Ok(_) => {
                            crate::would_block_if_equal(
                                &mut self.saved_raw_data,
                                &self.gdi_buffer,
                            )?;
                            &self.gdi_buffer
                        }
                        Err(err) => {
                            return Err(io::Error::new(io::ErrorKind::Other, err.to_string()));
                        }
                    }
                } else if self.wgc.is_some() {
                    self.release_frame()?;
                    let (src_tex, mut desc) = match self.wgc.as_mut() {
                        Some(wgc) => wgc.acquire_texture(timeout)?,
                        None => return Err(io::ErrorKind::AddrNotAvailable.into()),
                    };
                    let mut source = src_tex;
                    if desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                        source = self.tonemap(src_tex, &desc, true, false)?;
                        (*source).GetDesc(&mut desc);
                        // Tonemap already copied from `src_tex` into `hdr`'s SDR texture.
                        if let Some(wgc) = self.wgc.as_mut() {
                            wgc.release_acquired_slot()?;
                        }
                    }
                    if desc.Width as usize != self.width || desc.Height as usize != self.height {
                        if let Some(wgc) = self.wgc.as_mut() {
                            let _ = wgc.release_acquired_slot();
                        }
                        return Err(io::ErrorKind::ConnectionReset.into());
                    }
                    self.surface = match self.copy_to_staging_surface(source, &desc) {
                        Ok(surf) => ComPtr(surf),
                        Err(err) => {
                            if let Some(wgc) = self.wgc.as_mut() {
                                let _ = wgc.release_acquired_slot();
                            }
                            return Err(err);
                        }
                    };
                    // Staging CopyResource is already queued on `self.context`; release the
                    // shared WGC IPC slot as soon as `Map()` synchronizes GPU reads below,
                    // or explicitly on next `release_frame()`.
                    let mut rect: DXGI_MAPPED_RECT = mem::zeroed();
                    if let Err(err) = wrap_hresult((*self.surface.0).Map(&mut rect, DXGI_MAP_READ)) {
                        self.surface = ComPtr(ptr::null_mut());
                        if let Some(wgc) = self.wgc.as_mut() {
                            let _ = wgc.release_acquired_slot();
                        }
                        return Err(err);
                    }
                    self.frame_state = FrameState::Mapped;
                    if let Some(wgc) = self.wgc.as_mut() {
                        let _ = wgc.release_acquired_slot();
                    }
                    if rect.pBits.is_null()
                        || rect.Pitch <= 0
                        || (rect.Pitch as usize) < self.width * 4
                    {
                        let _ = self.release_frame();
                        return Err(io::Error::new(
                            io::ErrorKind::Other,
                            "Invalid mapped WGC staging surface",
                        ));
                    }
                    // WGC already delivers desktop-oriented (upright) frames.
                    slice::from_raw_parts(rect.pBits, rect.Pitch as usize * self.height)
                } else {
                    self.release_frame()?;
                    let r = self.load_frame(timeout)?;
                    let rotate = match self.display.rotation() {
                        DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED => kRotate0,
                        DXGI_MODE_ROTATION_ROTATE90 => kRotate90,
                        DXGI_MODE_ROTATION_ROTATE180 => kRotate180,
                        DXGI_MODE_ROTATION_ROTATE270 => kRotate270,
                        _ => {
                            return Err(io::Error::new(
                                io::ErrorKind::Other,
                                "Unknown rotation".to_string(),
                            ));
                        }
                    };
                    if rotate == kRotate0 {
                        slice::from_raw_parts(r.0, r.1 as usize * self.height)
                    } else {
                        self.rotated.resize(self.width * self.height * 4, 0);
                        crate::common::ARGBRotate(
                            r.0,
                            r.1,
                            self.rotated.as_mut_ptr(),
                            4 * self.width as i32,
                            if rotate == kRotate180 {
                                self.width
                            } else {
                                self.height
                            } as _,
                            if rotate != kRotate180 {
                                self.width
                            } else {
                                self.height
                            } as _,
                            rotate,
                        );
                        &self.rotated[..]
                    }
                }
            };
            Ok(result)
        }
    }

    fn get_texture(&mut self, timeout: UINT) -> io::Result<(*mut c_void, usize)> {
        unsafe {
            if self.wgc.is_some() {
                self.release_frame()?;
                let (src_tex, mut desc) = match self.wgc.as_mut() {
                    Some(wgc) => wgc.acquire_texture(timeout)?,
                    None => return Err(io::ErrorKind::AddrNotAvailable.into()),
                };
                let delivered = if desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                    let converted = self.tonemap(src_tex, &desc, true, true)?;
                    (*converted).GetDesc(&mut desc);
                    // Tonemap has already consumed `src_tex` into `hdr`'s SDR texture.
                    if let Some(wgc) = self.wgc.as_mut() {
                        wgc.release_acquired_slot()?;
                    }
                    converted
                } else {
                    src_tex
                };
                if desc.Width as usize != self.width || desc.Height as usize != self.height {
                    if let Some(wgc) = self.wgc.as_mut() {
                        let _ = wgc.release_acquired_slot();
                    }
                    return Err(io::ErrorKind::ConnectionReset.into());
                }
                if (desc.MiscFlags & D3D11_RESOURCE_MISC_SHARED) == 0 {
                    if let Some(wgc) = self.wgc.as_mut() {
                        let _ = wgc.release_acquired_slot();
                    }
                    return Err(io::ErrorKind::Unsupported.into());
                }
                (*delivered).AddRef();
                self.texture = ComPtr(delivered);
                // WGC already delivers desktop-oriented frames; no extra rotation needed.
                return Ok((self.texture.0 as *mut c_void, 0));
            }
            if self.duplication.0.is_null() {
                return Err(std::io::ErrorKind::AddrNotAvailable.into());
            }
            self.release_frame()?;
            let mut frame = ptr::null_mut();
            #[allow(invalid_value)]
            let mut info = mem::MaybeUninit::uninit().assume_init();

            wrap_hresult((*self.duplication.0).AcquireNextFrame(timeout, &mut info, &mut frame))?;
            self.frame_state = FrameState::Acquired;
            let frame = ComPtr(frame);

            if info.AccumulatedFrames == 0 || *info.LastPresentTime.QuadPart() == 0 {
                return Err(std::io::ErrorKind::WouldBlock.into());
            }

            let mut texture: *mut ID3D11Texture2D = ptr::null_mut();
            wrap_hresult((*frame.0).QueryInterface(
                &IID_ID3D11Texture2D,
                &mut texture as *mut *mut _ as *mut *mut _,
            ))?;
            if texture.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    "QueryInterface(ID3D11Texture2D) returned null",
                ));
            }
            let texture = ComPtr(texture);
            self.texture = texture;

            let mut frame_desc: D3D11_TEXTURE2D_DESC = mem::zeroed();
            (*self.texture.0).GetDesc(&mut frame_desc);
            if frame_desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                let converted = self.tonemap(self.texture.0, &frame_desc, false, true)?;
                (*converted).AddRef();
                self.texture = ComPtr(converted);
            }

            let mut final_texture = self.texture.0 as *mut c_void;
            let mut rotation = match self.display.rotation() {
                DXGI_MODE_ROTATION_ROTATE90 => 90,
                DXGI_MODE_ROTATION_ROTATE180 => 180,
                DXGI_MODE_ROTATION_ROTATE270 => 270,
                _ => 0,
            };
            if rotation != 0
                && !self.texture.is_null()
                && !self.rotate.video_context.is_null()
                && !self.rotate.video_device.is_null()
                && !self.rotate.video_processor_enum.is_null()
                && !self.rotate.video_processor.is_null()
            {
                let mut desc: D3D11_TEXTURE2D_DESC = mem::zeroed();
                (*self.texture.0).GetDesc(&mut desc);
                if rotation == 90 || rotation == 270 {
                    let tmp = desc.Width;
                    desc.Width = desc.Height;
                    desc.Height = tmp;
                }
                let target_key = (desc.Width, desc.Height, desc.Format);
                if self.rotate.texture.is_null() || self.rotate.texture_desc != Some(target_key) {
                    let mut rotated_texture: *mut ID3D11Texture2D = ptr::null_mut();
                    desc.MiscFlags = D3D11_RESOURCE_MISC_SHARED;
                    let mut hr =
                        (*self.device.0).CreateTexture2D(&desc, ptr::null(), &mut rotated_texture);
                    if hr != S_OK || rotated_texture.is_null() {
                        hbb_common::log::warn!(
                            "DXGI rotate CreateTexture2D with MISC_SHARED failed (hr={hr:#x}); falling back to non-shared texture"
                        );
                        desc.MiscFlags = 0;
                        rotated_texture = ptr::null_mut();
                        hr = (*self.device.0).CreateTexture2D(
                            &desc,
                            ptr::null(),
                            &mut rotated_texture,
                        );
                    }
                    if hr == S_OK && !rotated_texture.is_null() {
                        self.rotate.texture = ComPtr(rotated_texture);
                        self.rotate.texture_desc = Some(target_key);
                    } else {
                        self.rotate.texture = ComPtr(ptr::null_mut());
                        self.rotate.texture_desc = None;
                    }
                }
                if !self.rotate.texture.is_null()
                    && desc.Width == self.width as u32
                    && desc.Height == self.height as u32
                {
                    let input_view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                        FourCC: 0,
                        ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                        Texture2D: D3D11_TEX2D_VPIV {
                            ArraySlice: 0,
                            MipSlice: 0,
                        },
                    };
                    let mut input_view = ptr::null_mut();
                    let hr_in = (*self.rotate.video_device.0).CreateVideoProcessorInputView(
                        self.texture.0 as *mut _,
                        self.rotate.video_processor_enum.0 as *mut _,
                        &input_view_desc,
                        &mut input_view,
                    );
                    if hr_in == S_OK && !input_view.is_null() {
                        let input_view = ComPtr(input_view);
                        let mut output_view_desc: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC =
                            mem::zeroed();
                        output_view_desc.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
                        output_view_desc.u.Texture2D_mut().MipSlice = 0;
                        let mut output_view = ptr::null_mut();
                        let hr_out = (*self.rotate.video_device.0).CreateVideoProcessorOutputView(
                            self.rotate.texture.0 as *mut _,
                            self.rotate.video_processor_enum.0 as *mut _,
                            &output_view_desc,
                            &mut output_view,
                        );
                        if hr_out == S_OK && !output_view.is_null() {
                            let output_view = ComPtr(output_view);
                            let mut stream_data: D3D11_VIDEO_PROCESSOR_STREAM = mem::zeroed();
                            stream_data.Enable = TRUE;
                            stream_data.pInputSurface = input_view.0;
                            let hr_blt = (*self.rotate.video_context.0).VideoProcessorBlt(
                                self.rotate.video_processor.0,
                                output_view.0,
                                0,
                                1,
                                &stream_data,
                            );
                            if hr_blt == S_OK {
                                final_texture = self.rotate.texture.0 as *mut c_void;
                                rotation = 0;
                            }
                        }
                    }
                }
            }
            Ok((final_texture, rotation))
        }
    }

    fn release_frame(&mut self) -> io::Result<()> {
        let mut first_error = None;
        // Release the previous frame's desktop texture reference BEFORE ReleaseFrame()
        // to satisfy Microsoft's DXGI Desktop Duplication contract, and always unmap
        // staging surfaces even when WGC is active (`duplication` is null).
        self.texture = ComPtr(ptr::null_mut());
        if let Some(wgc) = self.wgc.as_mut() {
            if let Err(err) = wgc.release_acquired_slot() {
                first_error = Some(err);
            }
        }
        unsafe {
            if self.frame_state == FrameState::Mapped {
                let result = if self.fastlane {
                    if !self.duplication.is_null() {
                        wrap_hresult((*self.duplication.0).UnMapDesktopSurface())
                    } else {
                        Ok(())
                    }
                } else if !self.surface.is_null() {
                    let res = wrap_hresult((*self.surface.0).Unmap());
                    self.surface = ComPtr(ptr::null_mut());
                    res
                } else {
                    Ok(())
                };
                self.frame_state = if self.duplication.is_null() {
                    FrameState::Idle
                } else {
                    FrameState::Acquired
                };
                if let Err(err) = result {
                    first_error = Some(err);
                }
            }
            if !self.duplication.is_null() && self.frame_state == FrameState::Acquired {
                let result = wrap_hresult((*self.duplication.0).ReleaseFrame());
                self.frame_state = FrameState::Idle;
                if first_error.is_none() {
                    if let Err(err) = result {
                        first_error = Some(err);
                    }
                }
            }
        }
        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    pub fn device(&self) -> AdapterDevice {
        AdapterDevice {
            device: self.device.0 as _,
            vendor_id: self.adapter_desc1.VendorId,
            luid: ((self.adapter_desc1.AdapterLuid.HighPart as i64) << 32)
                | self.adapter_desc1.AdapterLuid.LowPart as i64,
        }
    }
}

impl Drop for Capturer {
    fn drop(&mut self) {
        if let Err(err) = self.release_frame() {
            eprintln!("DXGI frame cleanup failed: {err}");
        }
        self.hdr = None;
        self.clear_rotate();
        self.staging_surface = ComPtr(ptr::null_mut());
        self.staging_texture = ComPtr(ptr::null_mut());
        self.surface = ComPtr(ptr::null_mut());
        self.texture = ComPtr(ptr::null_mut());
        self.duplication = ComPtr(ptr::null_mut());
        self.wgc = None;
        self.flush_d3d_context();
    }
}

pub struct Displays {
    factory: ComPtr<IDXGIFactory1>,
    adapter: ComPtr<IDXGIAdapter1>,
    /// Index of the CURRENT adapter.
    nadapter: UINT,
    /// Index of the NEXT display to fetch.
    ndisplay: UINT,
}

impl Displays {
    pub fn new() -> io::Result<Displays> {
        let mut factory = ptr::null_mut();
        wrap_hresult(unsafe { CreateDXGIFactory1(&IID_IDXGIFactory1, &mut factory) })?;

        let factory = factory as *mut IDXGIFactory1;
        let mut adapter = ptr::null_mut();
        unsafe {
            // On error, our adapter is null, so it's fine.
            (*factory).EnumAdapters1(0, &mut adapter);
        };

        Ok(Displays {
            factory: ComPtr(factory),
            adapter: ComPtr(adapter),
            nadapter: 0,
            ndisplay: 0,
        })
    }

    pub fn get_from_gdi() -> Vec<Display> {
        let mut all = Vec::new();
        let mut i: DWORD = 0;
        loop {
            #[allow(invalid_value)]
            let mut d: DISPLAY_DEVICEW = unsafe { std::mem::MaybeUninit::uninit().assume_init() };
            d.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as _;
            let ok = unsafe { EnumDisplayDevicesW(std::ptr::null(), i, &mut d as _, 0) };
            if ok == FALSE {
                break;
            }
            i += 1;
            if 0 == (d.StateFlags & DISPLAY_DEVICE_ACTIVE)
                || (d.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER) > 0
            {
                continue;
            }
            // let is_primary = (d.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE) > 0;
            let mut disp = Display {
                inner: ComPtr(std::ptr::null_mut()),
                adapter: ComPtr(std::ptr::null_mut()),
                desc: unsafe { std::mem::zeroed() },
                gdi: true,
            };
            disp.desc.DeviceName = d.DeviceName;
            #[allow(invalid_value)]
            let mut m: DEVMODEW = unsafe { std::mem::MaybeUninit::uninit().assume_init() };
            m.dmSize = std::mem::size_of::<DEVMODEW>() as _;
            m.dmDriverExtra = 0;
            let ok = unsafe {
                EnumDisplaySettingsExW(
                    disp.desc.DeviceName.as_ptr(),
                    ENUM_CURRENT_SETTINGS,
                    &mut m as _,
                    0,
                )
            };
            if ok == FALSE {
                continue;
            }
            disp.desc.DesktopCoordinates.left = unsafe { m.u1.s2().dmPosition.x };
            disp.desc.DesktopCoordinates.top = unsafe { m.u1.s2().dmPosition.y };
            disp.desc.DesktopCoordinates.right =
                disp.desc.DesktopCoordinates.left + m.dmPelsWidth as i32;
            disp.desc.DesktopCoordinates.bottom =
                disp.desc.DesktopCoordinates.top + m.dmPelsHeight as i32;
            disp.desc.AttachedToDesktop = 1;
            all.push(disp);
        }
        all
    }

    // No Adapter => Some(None)
    // Non-Empty Adapter => Some(Some(OUTPUT))
    // End of Adapter => None
    fn read_and_invalidate(&mut self) -> Option<Option<Display>> {
        // If there is no adapter, there is nothing left for us to do.

        if self.adapter.is_null() {
            return Some(None);
        }

        // Otherwise, we get the next output of the current adapter.

        let output = unsafe {
            let mut output = ptr::null_mut();
            (*self.adapter.0).EnumOutputs(self.ndisplay, &mut output);
            ComPtr(output)
        };

        // If the current adapter is done, we free it.
        // We return None so the caller gets the next adapter and tries again.

        if output.is_null() {
            self.adapter = ComPtr(ptr::null_mut());
            return None;
        }

        // Advance to the next display.

        self.ndisplay += 1;

        // We get the display's details.

        let desc = unsafe {
            #[allow(invalid_value)]
            let mut desc = mem::MaybeUninit::uninit().assume_init();
            (*output.0).GetDesc(&mut desc);
            desc
        };

        // We cast it up to the version needed for desktop duplication.

        let mut inner: *mut IDXGIOutput1 = ptr::null_mut();
        unsafe {
            (*output.0).QueryInterface(&IID_IDXGIOutput1, &mut inner as *mut *mut _ as *mut *mut _);
        }

        // If it's null, we have an error.
        // So we act like the adapter is done.

        if inner.is_null() {
            self.adapter = ComPtr(ptr::null_mut());
            return None;
        }

        unsafe {
            (*self.adapter.0).AddRef();
        }

        Some(Some(Display {
            inner: ComPtr(inner),
            adapter: ComPtr(self.adapter.0),
            desc,
            gdi: false,
        }))
    }
}

impl Iterator for Displays {
    type Item = Display;
    fn next(&mut self) -> Option<Display> {
        // Multi-GPU systems (e.g. headless compute GPUs or iGPU + dGPU) can have
        // multiple consecutive adapters with 0 outputs before an adapter that owns
        // active monitors. Keep advancing until EnumAdapters1 returns null.
        loop {
            if let Some(res) = self.read_and_invalidate() {
                return res;
            }
            self.ndisplay = 0;
            self.nadapter += 1;

            self.adapter = unsafe {
                let mut adapter = ptr::null_mut();
                (*self.factory.0).EnumAdapters1(self.nadapter, &mut adapter);
                ComPtr(adapter)
            };
        }
    }
}

pub struct Display {
    inner: ComPtr<IDXGIOutput1>,
    adapter: ComPtr<IDXGIAdapter1>,
    desc: DXGI_OUTPUT_DESC,
    gdi: bool,
}

// optimized for updated region
// https://github.com/dchapyshev/aspia/blob/master/source/base/desktop/win/dxgi_output_duplicator.cc
// rotation
// https://github.com/bryal/dxgcap-rs/blob/master/src/lib.rs

impl Display {
    pub fn width(&self) -> LONG {
        self.desc.DesktopCoordinates.right - self.desc.DesktopCoordinates.left
    }

    pub fn height(&self) -> LONG {
        self.desc.DesktopCoordinates.bottom - self.desc.DesktopCoordinates.top
    }

    pub fn attached_to_desktop(&self) -> bool {
        self.desc.AttachedToDesktop != 0
    }

    pub fn rotation(&self) -> DXGI_MODE_ROTATION {
        self.desc.Rotation
    }

    fn create_gdi(&self) -> Option<CapturerGDI> {
        if let Ok(res) = CapturerGDI::new(self.name(), self.width(), self.height()) {
            Some(res)
        } else {
            None
        }
    }

    pub fn hmonitor(&self) -> HMONITOR {
        self.desc.Monitor
    }

    pub fn name(&self) -> &[u16] {
        let s = &self.desc.DeviceName;
        let i = s.iter().position(|&x| x == 0).unwrap_or(s.len());
        &s[..i]
    }

    pub fn is_online(&self) -> bool {
        self.desc.AttachedToDesktop != 0
    }

    pub fn origin(&self) -> (LONG, LONG) {
        (
            self.desc.DesktopCoordinates.left,
            self.desc.DesktopCoordinates.top,
        )
    }

    #[cfg(feature = "vram")]
    pub fn adapter_luid(&self) -> Option<i64> {
        unsafe {
            if !self.adapter.is_null() {
                #[allow(invalid_value)]
                let mut adapter_desc1 = mem::MaybeUninit::uninit().assume_init();
                if wrap_hresult((*self.adapter.0).GetDesc1(&mut adapter_desc1)).is_ok() {
                    let luid = ((adapter_desc1.AdapterLuid.HighPart as i64) << 32)
                        | adapter_desc1.AdapterLuid.LowPart as i64;
                    return Some(luid);
                }
            }
            None
        }
    }
}

fn wrap_hresult(x: HRESULT) -> io::Result<()> {
    use std::io::ErrorKind::*;
    Err((match x {
        S_OK => return Ok(()),
        DXGI_ERROR_ACCESS_LOST | DXGI_ERROR_DEVICE_REMOVED | DXGI_ERROR_DEVICE_RESET => {
            ConnectionReset
        }
        DXGI_ERROR_WAIT_TIMEOUT => TimedOut,
        DXGI_ERROR_INVALID_CALL => InvalidData,
        E_ACCESSDENIED => PermissionDenied,
        DXGI_ERROR_UNSUPPORTED => ConnectionRefused,
        DXGI_ERROR_NOT_CURRENTLY_AVAILABLE => Interrupted,
        DXGI_ERROR_SESSION_DISCONNECTED => ConnectionAborted,
        E_INVALIDARG => InvalidInput,
        _ => {
            // 0x8000ffff https://www.auslogics.com/en/articles/windows-10-update-error-0x8000ffff-fixed/
            return Err(io::Error::new(Other, format!("Error code: {:#X}", x)));
        }
    })
    .into())
}

struct Rotate {
    video_context: ComPtr<ID3D11VideoContext>,
    video_device: ComPtr<ID3D11VideoDevice>,
    video_processor_enum: ComPtr<ID3D11VideoProcessorEnumerator>,
    video_processor: ComPtr<ID3D11VideoProcessor>,
    texture: ComPtr<ID3D11Texture2D>,
    texture_desc: Option<(u32, u32, DXGI_FORMAT)>,
}
