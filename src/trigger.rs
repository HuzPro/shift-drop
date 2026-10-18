//! Spotting a file drag in progress, and the key taps that open a wheel during one.
//!
//! Windows has no "a drag started" event. While OLE's DoDragDrop runs, the source thread's mouse
//! capture belongs to OLE's tracking window (class CLIPBRDWNDCLASS). The Windows 11 drag tray
//! (ShellHost) grabs the foreground as soon as a drag starts, so we look for that capture on every
//! thread that owns such a window rather than on the foreground thread.

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput, VK_CONTROL, VK_LBUTTON,
    VK_MENU, VK_RBUTTON, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GUITHREADINFO, GetClassNameW, GetGUIThreadInfo, GetWindowThreadProcessId, HWND_MESSAGE,
};
use windows::core::{BOOL, w};

use crate::catalog::WheelKind;
use crate::settings::{Keys, Modifier};

fn button_down() -> bool {
    unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0 }
}

fn holds_capture(hwnd: HWND) -> bool {
    unsafe {
        let tid = GetWindowThreadProcessId(hwnd, None);
        let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        GetGUIThreadInfo(tid, &mut gti).is_ok() && gti.hwndCapture == hwnd
    }
}

fn is_tracker(hwnd: HWND) -> bool {
    let mut buf = [0u16; 32];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n]) == "CLIPBRDWNDCLASS"
}

unsafe extern "system" fn find_tracker(hwnd: HWND, found: LPARAM) -> BOOL {
    if is_tracker(hwnd) && holds_capture(hwnd) {
        unsafe { *(found.0 as *mut bool) = true };
        return BOOL(0);
    }
    BOOL(1)
}

/// True while some app is in an OLE drag-and-drop (Explorer, the desktop, browsers, ...).
pub fn drag_in_progress() -> bool {
    if !button_down() {
        return false;
    }
    unsafe {
        let mut after: Option<HWND> = None;
        while let Ok(h) = FindWindowExW(Some(HWND_MESSAGE), after, w!("CLIPBRDWNDCLASS"), None) {
            if h.is_invalid() {
                break;
            }
            if holds_capture(h) {
                return true;
            }
            after = Some(h);
        }
        let mut found = false;
        let _ = EnumWindows(Some(find_tracker), LPARAM(&mut found as *mut bool as isize));
        found
    }
}

/// A zero-distance mouse move, so the drag source hit-tests again and finds a window that just
/// appeared under a cursor that isn't moving.
pub fn nudge_pointer() {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: MOUSEEVENTF_MOVE, time: 0, dwExtraInfo: 0 } },
    };
    unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
}

pub fn modifier_of_vk(vk: u16) -> Option<Modifier> {
    match vk {
        v if v == VK_SHIFT.0 || v == 0xA0 || v == 0xA1 => Some(Modifier::Shift),
        v if v == VK_CONTROL.0 || v == 0xA2 || v == 0xA3 => Some(Modifier::Ctrl),
        v if v == VK_MENU.0 || v == 0xA4 || v == 0xA5 => Some(Modifier::Alt),
        _ => None,
    }
}

pub fn wheel_for(m: Modifier, keys: &Keys) -> Option<WheelKind> {
    if m == Modifier::Off {
        None
    } else if keys.convert == m {
        Some(WheelKind::Convert)
    } else if keys.tools == m {
        Some(WheelKind::Tools)
    } else if keys.actions == m {
        Some(WheelKind::Actions)
    } else {
        None
    }
}

/// Turns raw key transitions into "open this wheel". Only a key pressed after the drag began
/// counts, so Shift- or Ctrl-dragging in Explorer the usual way (move/copy) is left alone.
#[derive(Default)]
pub struct Keyboard {
    down: [bool; 3],
}

impl Keyboard {
    /// Feed every key event; returns the wheel to open when a trigger key goes down mid-drag.
    pub fn key(&mut self, vk: u16, pressed: bool, keys: &Keys, dragging: impl FnOnce() -> bool) -> Option<WheelKind> {
        let m = modifier_of_vk(vk)?;
        let slot = match m {
            Modifier::Shift => 0,
            Modifier::Ctrl => 1,
            Modifier::Alt => 2,
            Modifier::Off => return None,
        };
        let was = std::mem::replace(&mut self.down[slot], pressed);
        if !pressed || was {
            return None;
        }
        let wheel = wheel_for(m, keys)?;
        dragging().then_some(wheel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tapping_shift_during_a_drag_opens_the_convert_wheel() {
        let mut k = Keyboard::default();
        assert_eq!(k.key(0x10, true, &Keys::default(), || true), Some(WheelKind::Convert));
    }

    #[test]
    fn holding_a_key_does_not_reopen_the_wheel_on_every_repeat() {
        let mut k = Keyboard::default();
        let keys = Keys::default();
        assert!(k.key(0x11, true, &keys, || true).is_some());
        assert!(k.key(0x11, true, &keys, || true).is_none());
        k.key(0x11, false, &keys, || true);
        assert_eq!(k.key(0x11, true, &keys, || true), Some(WheelKind::Tools));
    }

    #[test]
    fn keys_pressed_when_nothing_is_being_dragged_are_ignored() {
        let mut k = Keyboard::default();
        assert_eq!(k.key(0x12, true, &Keys::default(), || false), None);
    }

    #[test]
    fn remapped_and_disabled_keys_follow_the_settings() {
        let keys = Keys { convert: Modifier::Ctrl, tools: Modifier::Off, actions: Modifier::Shift };
        let mut k = Keyboard::default();
        assert_eq!(k.key(0xA2, true, &keys, || true), Some(WheelKind::Convert));
        assert_eq!(k.key(0xA0, true, &keys, || true), Some(WheelKind::Actions));
        assert_eq!(k.key(0x12, true, &keys, || true), None);
    }

    #[test]
    fn letters_and_other_keys_never_open_anything() {
        let mut k = Keyboard::default();
        assert_eq!(k.key(b'C' as u16, true, &Keys::default(), || true), None);
    }
}
