// ============================================================================
// WINDOWS ADAPTER (Win32 Layered Click-Through Window + UpdateLayeredWindow)
// ============================================================================
#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null_mut;
    use windows::core::w;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
        SelectObject, StretchDIBits, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, SRCCOPY,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetSystemMetrics,
        PeekMessageW, RegisterClassW, ShowWindow, TranslateMessage, UpdateLayeredWindow, MSG,
        PM_REMOVE, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const BUF_W: i32 = 320;
    const BUF_H: i32 = 180;

    pub struct SpotlightOverlay {
        hwnd: HWND,
        is_visible: bool,
        pixels: Vec<u32>,
    }

    impl SpotlightOverlay {
        pub fn new() -> Self {
            unsafe {
                let h_instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
                let class_name = w!("EGZSpotlightOverlayClass");

                let wc = WNDCLASSW {
                    lpfnWndProc: Some(overlay_wnd_proc),
                    hInstance: h_instance,
                    lpszClassName: class_name,
                    ..Default::default()
                };
                let _ = RegisterClassW(&wc);

                let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
                let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
                let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1920);
                let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1080);

                let ex_style = WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE;

                let hwnd = CreateWindowExW(
                    ex_style,
                    class_name,
                    w!("EGZ Spotlight"),
                    WS_POPUP,
                    vx,
                    vy,
                    vw,
                    vh,
                    None,
                    None,
                    h_instance,
                    None,
                )
                .unwrap_or_default();

                Self {
                    hwnd,
                    is_visible: false,
                    pixels: vec![0u32; (BUF_W * BUF_H) as usize],
                }
            }
        }

        pub fn update(&mut self, cursor_x: i32, cursor_y: i32, max_opacity: f32, radius_px: f32) {
            if self.hwnd.0.is_null() {
                return;
            }

            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_REMOVE).into() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
                let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
                let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
                let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);

                if !self.is_visible {
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    self.is_visible = true;
                }

                let scale_x = vw as f32 / BUF_W as f32;
                let scale_y = vh as f32 / BUF_H as f32;
                let rel_cx = (cursor_x - vx) as f32;
                let rel_cy = (cursor_y - vy) as f32;
                let inner_r = radius_px.max(40.0);
                let feather_r = inner_r * 1.85;
                let max_alpha = (max_opacity.clamp(0.0, 0.85) * 255.0) as f32;

                for by in 0..BUF_H {
                    let py = (by as f32 + 0.5) * scale_y;
                    let dy = py - rel_cy;
                    for bx in 0..BUF_W {
                        let px = (bx as f32 + 0.5) * scale_x;
                        let dx = px - rel_cx;
                        let dist = (dx * dx + dy * dy).sqrt();

                        let t = if dist <= inner_r {
                            0.0
                        } else if dist >= feather_r {
                            1.0
                        } else {
                            let u = (dist - inner_r) / (feather_r - inner_r);
                            u * u * (3.0 - 2.0 * u)
                        };

                        let alpha = (t * max_alpha).round() as u32;
                        self.pixels[(by * BUF_W + bx) as usize] = alpha << 24;
                    }
                }

                let screen_dc = GetDC(None);
                let mem_dc = CreateCompatibleDC(screen_dc);

                let bmi_screen = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: vw,
                        biHeight: -vh,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };

                let mut bits_ptr: *mut c_void = null_mut();
                if let Ok(dib) = CreateDIBSection(
                    mem_dc,
                    &bmi_screen,
                    DIB_RGB_COLORS,
                    &mut bits_ptr,
                    None,
                    0,
                ) {
                    let old_obj = SelectObject(mem_dc, dib);

                    let bmi_src = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: BUF_W,
                            biHeight: -BUF_H,
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        },
                        ..Default::default()
                    };

                    let _ = StretchDIBits(
                        mem_dc,
                        0,
                        0,
                        vw,
                        vh,
                        0,
                        0,
                        BUF_W,
                        BUF_H,
                        Some(self.pixels.as_ptr() as *const c_void),
                        &bmi_src,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );

                    let pt_dst = POINT { x: vx, y: vy };
                    let size_dst = SIZE { cx: vw, cy: vh };
                    let pt_src = POINT { x: 0, y: 0 };
                    let blend = BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: 255,
                        AlphaFormat: AC_SRC_ALPHA as u8,
                    };

                    let _ = UpdateLayeredWindow(
                        self.hwnd,
                        screen_dc,
                        Some(&pt_dst),
                        Some(&size_dst),
                        mem_dc,
                        Some(&pt_src),
                        windows::Win32::Foundation::COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    );

                    SelectObject(mem_dc, old_obj);
                    let _ = DeleteObject(dib);
                }

                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
            }
        }

        pub fn hide(&mut self) {
            if self.is_visible && !self.hwnd.0.is_null() {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.is_visible = false;
            }
        }
    }

    impl Drop for SpotlightOverlay {
        fn drop(&mut self) {
            if !self.hwnd.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    unsafe extern "system" fn overlay_wnd_proc(
        hwnd: HWND,
        msg: u32,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, w_param, l_param)
    }
}

// ============================================================================
// MACOS ADAPTER (spotlight is a radial gradient layer drawn inside the
// magnifier window; see magnifier.rs. This type only forwards parameters.)
// ============================================================================
#[cfg(target_os = "macos")]
mod imp {
    pub struct SpotlightOverlay;

    impl SpotlightOverlay {
        pub fn new() -> Self {
            Self
        }

        pub fn update(&mut self, cursor_x: i32, cursor_y: i32, max_opacity: f32, radius_px: f32) {
            crate::magnifier::set_mac_spotlight(
                cursor_x as f32,
                cursor_y as f32,
                max_opacity.clamp(0.0, 0.85),
                radius_px,
            );
        }

        pub fn hide(&mut self) {
            crate::magnifier::set_mac_spotlight(0.0, 0.0, 0.0, 0.0);
        }
    }
}

pub use imp::SpotlightOverlay;
