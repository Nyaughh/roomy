//! Windows 11 snap layouts for the maximize button in our own title bar.
//!
//! Windows only offers snap layouts over a window that answers `HTMAXBUTTON`
//! to a hit test, but the web view covers the whole window and swallows the
//! pointer. Handing the hit test down to the main window doesn't work: the
//! web view's content lives on another thread (another process, even), and
//! `HTTRANSPARENT` only passes it to windows on the same thread. So a tiny,
//! invisible child window sits on top of our maximize button and answers
//! `HTMAXBUTTON` itself. From then on the button behaves like a native one:
//! hover shows snap layouts, a click maximizes or restores the main window.
//! The web page can't see the pointer there anymore, so hover and press
//! states are sent to it as `maximize-button-state` events.

/// The maximize button's box in CSS pixels, plus the page's device pixel ratio.
#[derive(Debug, Clone, Copy)]
pub struct ButtonRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

impl ButtonRect {
    /// Physical pixels in the window's client area: (left, top, width, height).
    pub fn to_physical(self) -> Option<(i32, i32, i32, i32)> {
        let ok = [self.x, self.y, self.width, self.height, self.scale]
            .iter()
            .all(|v| v.is_finite())
            && self.scale > 0.0
            && self.width > 0.0
            && self.height > 0.0;
        if !ok {
            return None;
        }
        let px = |v: f64| (v * self.scale).round() as i32;
        let (left, top) = (px(self.x), px(self.y));
        let (right, bottom) = (px(self.x + self.width), px(self.y + self.height));
        (right > left && bottom > top).then_some((left, top, right - left, bottom - top))
    }
}

#[cfg(windows)]
pub fn set_rect(window: &tauri::WebviewWindow, rect: ButtonRect) {
    use tauri::Manager;
    let Some(phys) = rect.to_physical() else {
        return;
    };
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let parent = hwnd.0 as isize;
    let app = window.app_handle().clone();
    let _ = window.run_on_main_thread(move || imp::place(app, parent, phys));
}

#[cfg(not(windows))]
pub fn set_rect(_window: &tauri::WebviewWindow, _rect: ButtonRect) {}

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;
    use tauri::{AppHandle, Emitter};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::PtInRect;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, GetWindowRect, IsZoomed, RegisterClassExW, SetWindowPos,
        ShowWindow, HTMAXBUTTON, HWND_TOP, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_SHOWWINDOW,
        SW_MAXIMIZE, SW_RESTORE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN,
        WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_NCRBUTTONDOWN, WM_NCRBUTTONUP,
        WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_VISIBLE,
    };

    const EVENT: &str = "maximize-button-state";

    struct State {
        app: AppHandle,
        parent: isize,
        child: isize,
        hovering: bool,
        pressed: bool,
    }

    thread_local! {
        static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// Create the button window on first use, then keep it over the button.
    pub fn place(app: AppHandle, parent: isize, (x, y, w, h): (i32, i32, i32, i32)) {
        let existing = STATE.with_borrow(|s| {
            s.as_ref()
                .filter(|st| st.parent == parent)
                .map(|st| st.child)
        });
        let child = match existing {
            Some(c) => c,
            None => {
                let Some(c) = (unsafe { create(parent) }) else {
                    return;
                };
                STATE.set(Some(State {
                    app,
                    parent,
                    child: c,
                    hovering: false,
                    pressed: false,
                }));
                c
            }
        };
        unsafe {
            // Above the web view, which covers the rest of the window.
            SetWindowPos(
                child as HWND,
                HWND_TOP,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
            );
        }
    }

    unsafe fn create(parent: isize) -> Option<isize> {
        let class = wide("RoomyMaximizeButton");
        let instance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(button_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        // Fails harmlessly if the class already exists.
        RegisterClassExW(&wc);
        let child = CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            parent as HWND,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        (!child.is_null()).then_some(child as isize)
    }

    /// Update hover/press state; returns the event to send, if it changed.
    fn update(hovering: bool, pressed: bool) -> Option<(AppHandle, &'static str)> {
        STATE.with_borrow_mut(|s| {
            let st = s.as_mut()?;
            if st.hovering == hovering && st.pressed == pressed {
                return None;
            }
            st.hovering = hovering;
            st.pressed = pressed;
            let name = match (hovering, pressed) {
                (_, true) => "pressed",
                (true, false) => "hover",
                _ => "",
            };
            Some((st.app.clone(), name))
        })
    }

    fn set(hovering: bool, pressed: bool) {
        // Emit outside the borrow: it may re-enter the window procedure.
        if let Some((app, name)) = update(hovering, pressed) {
            let _ = app.emit(EVENT, name);
        }
    }

    fn is_pressed() -> bool {
        STATE.with_borrow(|s| s.as_ref().is_some_and(|st| st.pressed))
    }

    fn main_window() -> Option<HWND> {
        STATE.with_borrow(|s| s.as_ref().map(|st| st.parent as HWND))
    }

    /// Is the screen point in a mouse message's `lParam` inside this window?
    unsafe fn under_pointer(hwnd: HWND, lp: LPARAM) -> bool {
        let pt = POINT {
            x: (lp & 0xffff) as i16 as i32,
            y: ((lp >> 16) & 0xffff) as i16 as i32,
        };
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        GetWindowRect(hwnd, &mut r) != 0 && PtInRect(&r, pt) != 0
    }

    unsafe extern "system" fn button_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            // This answer is what makes Windows 11 offer snap layouts here.
            WM_NCHITTEST => return HTMAXBUTTON as LRESULT,
            // A move queued before the window resized can arrive once the
            // button is no longer under the pointer; no leave would follow.
            WM_NCMOUSEMOVE if !under_pointer(hwnd, lp) => {
                set(false, false);
                return 0;
            }
            WM_NCMOUSEMOVE => {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
                set(true, is_pressed());
                return 0;
            }
            WM_NCMOUSELEAVE => set(false, false),
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                set(true, true);
                return 0;
            }
            WM_NCLBUTTONUP => {
                if is_pressed() {
                    set(true, false);
                    if let Some(top) = main_window() {
                        let cmd = if IsZoomed(top) != 0 {
                            SW_RESTORE
                        } else {
                            SW_MAXIMIZE
                        };
                        ShowWindow(top, cmd);
                    }
                    // The button just moved out from under the pointer.
                    set(false, false);
                }
                return 0;
            }
            // No window menu on the button.
            WM_NCRBUTTONDOWN | WM_NCRBUTTONUP => return 0,
            WM_NCDESTROY => {
                let ours =
                    STATE.with_borrow(|s| s.as_ref().is_some_and(|st| st.child == hwnd as isize));
                if ours {
                    STATE.set(None);
                }
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::ButtonRect;

    #[test]
    fn converts_css_pixels_to_physical() {
        let r = ButtonRect {
            x: 1082.0,
            y: 0.0,
            width: 46.0,
            height: 36.0,
            scale: 1.5,
        };
        assert_eq!(r.to_physical(), Some((1623, 0, 69, 54)));
    }

    #[test]
    fn rejects_nonsense() {
        let base = ButtonRect {
            x: 0.0,
            y: 0.0,
            width: 46.0,
            height: 36.0,
            scale: 1.0,
        };
        assert!(ButtonRect { scale: 0.0, ..base }.to_physical().is_none());
        assert!(ButtonRect { width: 0.0, ..base }.to_physical().is_none());
        assert!(ButtonRect {
            x: f64::NAN,
            ..base
        }
        .to_physical()
        .is_none());
        assert!(ButtonRect {
            height: f64::INFINITY,
            ..base
        }
        .to_physical()
        .is_none());
    }
}
