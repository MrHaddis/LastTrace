//! Own-window geometry only: an initial work-area placement and a native
//! rounded region. No hook, system preference change, or custom input path.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Placement {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

fn centered_in_work_area(work: [i32; 4], width: i32, height: i32) -> Option<Placement> {
    let [left, top, right, bottom] = work;
    let available_width = right.checked_sub(left)?;
    let available_height = bottom.checked_sub(top)?;
    if available_width <= 0 || available_height <= 0 || width <= 0 || height <= 0 {
        return None;
    }
    let width = width.min(available_width);
    let height = height.min(available_height);
    Some(Placement {
        x: left + (available_width - width) / 2,
        y: top + (available_height - height) / 2,
        width,
        height,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outline {
    Square,
    Rounded {
        width: i32,
        height: i32,
        diameter: i32,
    },
}

fn outline(width: i32, height: i32, native_scale: f32, maximized_or_fullscreen: bool) -> Outline {
    if maximized_or_fullscreen || width < 2 || height < 2 {
        return Outline::Square;
    }
    let scale = if native_scale.is_finite() {
        native_scale.clamp(0.5, 5.)
    } else {
        1.
    };
    Outline::Rounded {
        width,
        height,
        diameter: (28. * scale).round() as i32,
    }
}

#[cfg(windows)]
pub(crate) use native::WindowShape;

#[cfg(windows)]
mod native {
    use super::{Outline, centered_in_work_area, outline};
    use eframe::egui::Context;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{ffi::c_void, mem::size_of, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::{
            CreateRoundRectRgn, DeleteObject, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST,
            MONITORINFO, MonitorFromWindow, SetWindowRgn,
        },
        UI::WindowsAndMessaging::{
            GetWindowRect, IsIconic, IsZoomed, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
        },
    };

    #[derive(Default)]
    pub(crate) struct WindowShape {
        hwnd_key: usize,
        placed: bool,
        applied: Option<Outline>,
    }

    impl WindowShape {
        pub(crate) fn sync(&mut self, ctx: &Context, frame: &eframe::Frame) {
            let Ok(handle) = frame.window_handle() else {
                return;
            };
            let RawWindowHandle::Win32(win) = handle.as_raw() else {
                return;
            };
            let hwnd: HWND = win.hwnd.get() as *mut c_void;
            let key = hwnd as usize;
            if self.hwnd_key != key {
                *self = Self {
                    hwnd_key: key,
                    ..Default::default()
                };
            }

            // Inputs are scoped to eframe's live window and executed on its UI thread.
            if unsafe { IsIconic(hwnd) } != 0 {
                return;
            }
            let (scale, fullscreen) = ctx.input(|i| {
                let v = i.viewport();
                (
                    v.native_pixels_per_point.unwrap_or(1.),
                    v.fullscreen.unwrap_or(false),
                )
            });
            let filling_monitor = fullscreen || unsafe { IsZoomed(hwnd) } != 0;

            if !self.placed {
                self.placed = true; // Never recenter in response to a user drag or resize.
                if !filling_monitor {
                    center_once(hwnd);
                }
            }
            let Some(rect) = window_rect(hwnd) else {
                return;
            };
            let target = outline(
                rect.right.saturating_sub(rect.left),
                rect.bottom.saturating_sub(rect.top),
                scale,
                filling_monitor,
            );
            if self.applied != Some(target) && apply_outline(hwnd, target) {
                self.applied = Some(target);
            }
        }
    }

    fn window_rect(hwnd: HWND) -> Option<RECT> {
        let mut rect = RECT::default();
        (unsafe { GetWindowRect(hwnd, &mut rect) } != 0).then_some(rect)
    }

    fn center_once(hwnd: HWND) {
        let Some(rect) = window_rect(hwnd) else {
            return;
        };
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if monitor.is_null() {
            return;
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return;
        }
        let work = info.rcWork;
        let width = rect.right.saturating_sub(rect.left);
        let height = rect.bottom.saturating_sub(rect.top);
        let Some(p) = centered_in_work_area(
            [work.left, work.top, work.right, work.bottom],
            width,
            height,
        ) else {
            return;
        };
        if (rect.left, rect.top, width, height) != (p.x, p.y, p.width, p.height) {
            // No activation, changing focus, or changing window z-order.
            unsafe {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    p.x,
                    p.y,
                    p.width,
                    p.height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }

    fn apply_outline(hwnd: HWND, target: Outline) -> bool {
        match target {
            Outline::Square => unsafe { SetWindowRgn(hwnd, null_mut(), 1) != 0 },
            Outline::Rounded {
                width,
                height,
                diameter,
            } => {
                let diameter = diameter.min(width).min(height);
                if width > 131_072 || height > 131_072 {
                    return false;
                }
                let region = unsafe { CreateRoundRectRgn(0, 0, width, height, diameter, diameter) };
                if region.is_null() {
                    return false;
                }
                if unsafe { SetWindowRgn(hwnd, region, 1) } != 0 {
                    // Windows takes ownership of the region on success.
                    true
                } else {
                    unsafe {
                        DeleteObject(region.cast());
                    }
                    false
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centers_in_usable_area_and_respects_taskbar() {
        assert_eq!(
            centered_in_work_area([0, 0, 1920, 1040], 1450, 850),
            Some(Placement {
                x: 235,
                y: 95,
                width: 1450,
                height: 850
            }),
        );
    }

    #[test]
    fn fits_small_or_secondary_screens_with_negative_coordinates() {
        assert_eq!(
            centered_in_work_area([-1366, 0, 0, 720], 1450, 850),
            Some(Placement {
                x: -1366,
                y: 0,
                width: 1366,
                height: 720
            }),
        );
        assert_eq!(
            centered_in_work_area([-1920, -1080, 0, -40], 960, 520),
            Some(Placement {
                x: -1440,
                y: -820,
                width: 960,
                height: 520
            }),
        );
        assert!(centered_in_work_area([400, 0, 200, 10], 100, 100).is_none());
    }

    #[test]
    fn corners_scale_with_dpi_and_disappear_when_maximized() {
        assert_eq!(
            outline(1450, 850, 1.5, false),
            Outline::Rounded {
                width: 1450,
                height: 850,
                diameter: 42
            }
        );
        assert_eq!(outline(1920, 1040, 1.5, true), Outline::Square);
        assert_eq!(outline(0, 0, 1., false), Outline::Square);
    }
}
