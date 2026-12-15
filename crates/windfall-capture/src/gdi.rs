//! GDI BitBlt capture: the always-there fallback (works over RDP, in CI and
//! on every Windows version).

#[cfg(windows)]
mod imp {
    use thiserror::Error;
    use windfall_core::frame::RawFrame;
    use windfall_core::types::Rect;

    #[derive(Debug, Error)]
    pub enum GdiError {
        #[error("GetDC failed")]
        NoDc,
        #[error("BitBlt failed")]
        Blit,
        #[error("GetDIBits failed")]
        Dib,
    }

    /// Grab one region of the desktop as BGRA pixels.
    pub fn grab(region: Rect) -> Result<RawFrame, GdiError> {
        use windows::Win32::Graphics::Gdi::{
            BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
            GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT,
            DIB_RGB_COLORS, SRCCOPY,
        };
        if region.is_empty() {
            return Err(GdiError::Blit);
        }
        let w = region.width;
        let h = region.height;
        // SAFETY: classic GDI screen copy; every handle is released below.
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                return Err(GdiError::NoDc);
            }
            let mem = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp);
            let ok = BitBlt(
                mem,
                0,
                0,
                w,
                h,
                screen,
                region.x,
                region.y,
                SRCCOPY | CAPTUREBLT,
            )
            .is_ok();

            let mut bi = BITMAPINFO::default();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h; // top-down
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB.0;
            let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
            let lines = if ok {
                GetDIBits(
                    mem,
                    bmp,
                    0,
                    h as u32,
                    Some(buf.as_mut_ptr().cast()),
                    &mut bi,
                    DIB_RGB_COLORS,
                )
            } else {
                0
            };

            SelectObject(mem, old);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);

            if !ok {
                return Err(GdiError::Blit);
            }
            if lines == 0 {
                return Err(GdiError::Dib);
            }
            Ok(RawFrame::new(w as u32, h as u32, buf))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn grabs_a_real_screen_region() {
            let f = grab(Rect::new(0, 0, 64, 48)).unwrap();
            assert_eq!((f.width, f.height), (64, 48));
            assert_eq!(f.bgra.len(), 64 * 48 * 4);
        }

        #[test]
        fn empty_region_is_refused() {
            assert!(grab(Rect::new(0, 0, 0, 0)).is_err());
        }
    }
}

#[cfg(windows)]
pub use imp::*;
