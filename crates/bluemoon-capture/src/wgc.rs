//! Windows Graphics Capture (WGC) backend: GPU capture of a monitor or a
//! window, read back into CPU pixels.
//!
//! Flow: D3D11 device -> WinRT interop device -> `GraphicsCaptureItem` for the
//! target -> frame pool + session -> poll `TryGetNextFrame` -> copy the
//! texture to a staging texture -> map -> copy rows (respecting RowPitch).
//!
//! Everything lives on the capture thread; no COM pointer crosses threads.

#[cfg(windows)]
mod imp {
    use bluemoon_core::frame::RawFrame;
    use bluemoon_core::types::Rect;
    use thiserror::Error;

    #[derive(Debug, Error)]
    pub enum WgcError {
        #[error("D3D11: {0}")]
        D3d(String),
        #[error("WinRT: {0}")]
        WinRt(String),
        #[error("no frame arrived within the timeout")]
        Timeout,
        #[error("capture item refused")]
        Item,
    }

    fn e(err: windows::core::Error) -> WgcError {
        WgcError::WinRt(err.to_string())
    }

    /// Keeps COM initialized for as long as a WGC object lives. WinRT needs
    /// an apartment on the calling thread; the frame pool is not agile.
    pub struct ComGuard {
        uninit: bool,
    }

    impl ComGuard {
        pub fn init() -> Result<Self, WgcError> {
            use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE};
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
            // SAFETY: balanced by Drop whenever the call incremented the
            // thread's init count (S_OK and S_FALSE both do; only
            // RPC_E_CHANGED_MODE leaves the count untouched).
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr == S_FALSE || hr.is_ok() {
                Ok(Self { uninit: true })
            } else if hr == RPC_E_CHANGED_MODE {
                Ok(Self { uninit: false }) // an STA already exists: not ours to undo
            } else {
                Err(WgcError::WinRt(format!("CoInitializeEx failed: {hr:?}")))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.uninit {
                // SAFETY: balances our own CoInitializeEx.
                unsafe { windows::Win32::System::Com::CoUninitialize() };
            }
        }
    }

    /// Keeps `GraphicsCapture.dll` mapped for the lifetime of the process.
    ///
    /// WGC runs an internal worker thread (a `CreateThread` started inside
    /// `GraphicsCapture.dll`) that can still be alive for a short while after
    /// the last frame pool and session are released. COM refcounts the module
    /// per live object, so under create/destroy cycles the DLL can be unmapped
    /// while that thread is still running, and the thread then faults
    /// executing at an unmapped address (`0xc0000005` in `GraphicsCapture.dll`;
    /// reproduced under parallel `cargo test` with two real capture sessions).
    /// Holding one extra load count for the whole process removes the race at
    /// the cost of ~250 KB of resident code.
    fn pin_graphics_capture_dll() {
        use std::sync::OnceLock;
        use windows::core::w;
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::System::LibraryLoader::{
            GetModuleHandleExW, LoadLibraryW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            GET_MODULE_HANDLE_EX_FLAG_PIN,
        };
        static PINNED: OnceLock<()> = OnceLock::new();
        PINNED.get_or_init(|| {
            // SAFETY: plain LoadLibraryW of a system DLL. The returned handle
            // is deliberately never freed, so the module load count can never
            // fall to zero while the process lives.
            if let Ok(h) = unsafe { LoadLibraryW(w!("GraphicsCapture.dll")) } {
                let mut out = HMODULE::default();
                // Belt and braces: PIN makes FreeLibrary from any component a
                // no-op for this module. The module's base address is a valid
                // "address in the module" for FROM_ADDRESS.
                // SAFETY: `h` is a live module handle from LoadLibraryW.
                let _ = unsafe {
                    GetModuleHandleExW(
                        GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                        windows::core::PCWSTR(h.0 as *const u16),
                        &mut out,
                    )
                };
            }
        });
    }

    pub struct WgcCapture {
        // `_com` MUST be declared last: struct fields drop in declaration
        // order, and every WinRT/COM pointer below must be released while COM
        // is still initialized on this thread.
        _device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
        context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        pool: windows::Graphics::Capture::Direct3D11CaptureFramePool,
        session: windows::Graphics::Capture::GraphicsCaptureSession,
        _item: windows::Graphics::Capture::GraphicsCaptureItem,
        _com: ComGuard,
        width: u32,
        height: u32,
    }

    impl WgcCapture {
        /// Capture the monitor containing `region`.
        pub fn for_monitor(region: Rect) -> Result<Self, WgcError> {
            use windows::Win32::Foundation::RECT;
            use windows::Win32::Graphics::Gdi::MonitorFromRect;
            use windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST;
            let r = RECT {
                left: region.x,
                top: region.y,
                right: region.x + region.width,
                bottom: region.y + region.height,
            };
            // SAFETY: pure query.
            let hmon = unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST) };
            Self::new(ItemTarget::Monitor(hmon.0 as isize))
        }

        /// Capture one window.
        pub fn for_window(hwnd: isize) -> Result<Self, WgcError> {
            Self::new(ItemTarget::Window(hwnd))
        }

        fn new(target: ItemTarget) -> Result<Self, WgcError> {
            pin_graphics_capture_dll();
            let com = ComGuard::init()?;
            use windows::core::{Interface, HSTRING};
            use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
            use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
            use windows::Graphics::DirectX::DirectXPixelFormat;
            use windows::Win32::Foundation::HINSTANCE;
            use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
            use windows::Win32::Graphics::Direct3D11::{
                D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
            };
            use windows::Win32::Graphics::Dxgi::IDXGIDevice;
            use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
            use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
            use windows::Win32::System::WinRT::RoGetActivationFactory;

            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            // SAFETY: standard D3D11 device creation; outputs are checked.
            unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    HINSTANCE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
                .map_err(|err| WgcError::D3d(err.to_string()))?;
            }
            let device = device.ok_or_else(|| WgcError::D3d("no device".into()))?;
            let context = context.ok_or_else(|| WgcError::D3d("no context".into()))?;

            // SAFETY: COM/WinRT calls on this thread; the interop object is
            // created by the activation factory.
            let (graphics_device, item) = unsafe {
                let dxgi: IDXGIDevice = device.cast().map_err(e)?;
                let inspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi).map_err(e)?;
                let graphics_device: IDirect3DDevice = inspectable.cast().map_err(e)?;
                let interop: IGraphicsCaptureItemInterop = RoGetActivationFactory(&HSTRING::from(
                    "Windows.Graphics.Capture.GraphicsCaptureItem",
                ))
                .map_err(e)?;
                let item: GraphicsCaptureItem = match target {
                    ItemTarget::Monitor(hmon) => interop
                        .CreateForMonitor(windows::Win32::Graphics::Gdi::HMONITOR(
                            hmon as *mut core::ffi::c_void,
                        ))
                        .map_err(e)?,
                    ItemTarget::Window(hwnd) => interop
                        .CreateForWindow(windows::Win32::Foundation::HWND(
                            hwnd as *mut core::ffi::c_void,
                        ))
                        .map_err(e)?,
                };
                (graphics_device, item)
            };

            let size = item.Size().map_err(e)?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &graphics_device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                size,
            )
            .map_err(e)?;
            let session = pool.CreateCaptureSession(&item).map_err(e)?;
            // No cursor in frames; no yellow border where Windows allows it.
            let _ = session.SetIsCursorCaptureEnabled(false);
            let _ = session.SetIsBorderRequired(false);
            session.StartCapture().map_err(e)?;
            Ok(Self {
                _com: com,
                _device: device,
                context,
                pool,
                session,
                _item: item,
                width: size.Width as u32,
                height: size.Height as u32,
            })
        }

        /// The captured surface size.
        pub fn size(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        /// Wait for the next frame and copy it to CPU pixels (BGRA).
        pub fn grab(&mut self) -> Result<RawFrame, WgcError> {
            use windows::core::Interface;
            use windows::Graphics::DirectX::Direct3D11::IDirect3DSurface;
            use windows::Win32::Graphics::Direct3D11::{
                ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_STAGING,
            };

            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(800);
            let frame = loop {
                match self.pool.TryGetNextFrame() {
                    Ok(f) => break f,
                    Err(_) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => return Err(WgcError::Timeout),
                }
            };
            // SAFETY: the frame is alive; the staging texture is created and
            // mapped/unmapped before the frame drops.
            unsafe {
                use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
                let surface: IDirect3DSurface = frame.Surface().map_err(e)?;
                // The WinRT surface wraps a DXGI resource; this is the
                // documented way to get at the underlying texture.
                let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(e)?;
                let texture: ID3D11Texture2D = access.GetInterface().map_err(e)?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                texture.GetDesc(&mut desc);
                let w = desc.Width;
                let h = desc.Height;
                desc.BindFlags = 0;
                desc.MiscFlags = 0;
                desc.ArraySize = 1;
                desc.MipLevels = 1;
                desc.Usage = D3D11_USAGE_STAGING;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                let mut staging: Option<ID3D11Texture2D> = None;
                self._device
                    .CreateTexture2D(&desc, None, Some(&mut staging))
                    .map_err(|err| WgcError::D3d(err.to_string()))?;
                let staging = staging.ok_or_else(|| WgcError::D3d("no staging texture".into()))?;
                self.context.CopyResource(&staging, &texture);
                let mut mapped =
                    windows::Win32::Graphics::Direct3D11::D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .map_err(|err| WgcError::D3d(err.to_string()))?;
                let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
                let row_pitch = mapped.RowPitch as usize;
                let src = mapped.pData as *const u8;
                for y in 0..h as usize {
                    std::ptr::copy_nonoverlapping(
                        src.add(y * row_pitch),
                        out.as_mut_ptr().add(y * (w as usize) * 4),
                        (w as usize) * 4,
                    );
                }
                self.context.Unmap(&staging, 0);
                Ok(RawFrame::new(w, h, out))
            }
        }
    }

    impl Drop for WgcCapture {
        fn drop(&mut self) {
            let _ = self.session.Close();
            let _ = self.pool.Close();
        }
    }

    enum ItemTarget {
        Monitor(isize),
        Window(isize),
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn captures_the_primary_monitor() {
            // A real GPU capture on this machine: the first frame must be
            // non-empty and the right shape.
            let region = crate::display::pick_display(0).unwrap().rect;
            let mut cap = WgcCapture::for_monitor(region).expect("WGC available");
            let f = cap.grab().expect("first frame");
            assert!(f.width > 0 && f.height > 0);
            assert_eq!(f.bgra.len(), (f.width * f.height * 4) as usize);
        }

        #[test]
        fn graphics_capture_dll_stays_mapped_after_drop() {
            // Regression: the WGC worker thread must never outlive the
            // module's code. `pin_graphics_capture_dll` holds a permanent
            // load count, so the module is still mapped after a full
            // create -> grab -> drop -> CoUninitialize cycle.
            let region = crate::display::pick_display(0).unwrap().rect;
            {
                let mut cap = WgcCapture::for_monitor(region).expect("WGC available");
                let _ = cap.grab();
            }
            // SAFETY: pure module lookup.
            let h = unsafe {
                windows::Win32::System::LibraryLoader::GetModuleHandleW(windows::core::w!(
                    "GraphicsCapture.dll"
                ))
            };
            assert!(
                matches!(&h, Ok(m) if !m.0.is_null()),
                "GraphicsCapture.dll was unloaded: {h:?}"
            );
        }
    }
}

#[cfg(windows)]
pub use imp::*;
