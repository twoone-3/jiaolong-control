//! Windows system tray icon for JiaoLong Control.
//!
//! A dedicated thread owns a hidden message window and the `Shell_NotifyIconW`
//! icon. Tray clicks only touch Win32 state and an atomic pending-command
//! word; the GPUI side polls [`take_pending`] from its normal UI loop, so no
//! GPUI / `Rc` state is ever accessed from the tray thread.

#![allow(unsafe_op_in_unsafe_fn)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::Duration;

use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, HBRUSH, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, HCURSOR, HICON,
    ICONINFO, IsIconic, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE, WM_APP,
    WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK, WM_NULL, WM_RBUTTONUP, WNDCLASS_STYLES,
    WNDCLASSW, WS_POPUP,
};
use windows::core::PCWSTR;

const TRAY_TIP: &str = "蛟龙控制中心";
const TRAY_CLASS: &str = "JiaoLongControlTrayClass";
const TRAY_TITLE: &str = "JiaoLongControlTray";
const TRAY_ICON_ID: u32 = 1;
const WM_TRAY: u32 = WM_APP + 1;
const CMD_SHOW: usize = 1001;
const CMD_EXIT: usize = 1002;

pub const PENDING_SHOW: u8 = 1;
pub const PENDING_EXIT: u8 = 2;

struct TrayShared {
    main_hwnd: AtomicIsize,
    icon: AtomicIsize,
    taskbar_created: AtomicU32,
    pending: AtomicU8,
}

static SHARED: OnceLock<Arc<TrayShared>> = OnceLock::new();

fn shared() -> &'static Arc<TrayShared> {
    SHARED.get_or_init(|| {
        Arc::new(TrayShared {
            main_hwnd: AtomicIsize::new(0),
            icon: AtomicIsize::new(0),
            taskbar_created: AtomicU32::new(0),
            pending: AtomicU8::new(0),
        })
    })
}

/// Pending tray commands since the last call (bitmask of [`PENDING_SHOW`] / [`PENDING_EXIT`]).
pub fn take_pending() -> u8 {
    shared().pending.swap(0, Ordering::SeqCst)
}

/// Returns the native HWND of a GPUI window.
pub fn window_hwnd(window: &Window) -> Option<isize> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// Hides the main window (close-to-tray).
pub fn hide_main_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let _ = ShowWindow(HWND(hwnd as *mut c_void), SW_HIDE);
    }
}

pub fn show_main_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let handle = HWND(hwnd as *mut c_void);
        if IsIconic(handle).as_bool() {
            let _ = ShowWindow(handle, SW_RESTORE);
        } else {
            let _ = ShowWindow(handle, SW_SHOW);
        }
        let _ = SetForegroundWindow(handle);
    }
}

/// Owns the tray thread; dropping it posts `WM_CLOSE` so the icon is removed.
pub struct TrayHandle {
    hwnd: isize,
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        if self.hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.hwnd as *mut c_void)),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

/// Starts the tray thread and returns once the tray icon has been added.
pub fn spawn(main_hwnd: isize) -> Option<TrayHandle> {
    let sh = shared();
    sh.main_hwnd.store(main_hwnd, Ordering::SeqCst);
    let taskbar_created = unsafe {
        RegisterWindowMessageW(PCWSTR(
            "TaskbarCreated"
                .encode_utf16()
                .collect::<Vec<u16>>()
                .as_ptr(),
        ))
    };
    sh.taskbar_created.store(taskbar_created, Ordering::SeqCst);

    let (tx, rx) = mpsc::sync_channel::<isize>(1);
    std::thread::Builder::new()
        .name("jlc-tray".into())
        .spawn(move || tray_thread(tx))
        .ok()?;
    let hwnd = rx.recv_timeout(Duration::from_secs(3)).ok()?;
    if hwnd == 0 {
        return None;
    }
    Some(TrayHandle { hwnd })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn tray_thread(ready: mpsc::SyncSender<isize>) {
    unsafe {
        let class = wide(TRAY_CLASS);
        let title = wide(TRAY_TITLE);
        let Ok(module) = GetModuleHandleW(None) else {
            let _ = ready.send(0);
            return;
        };
        let hinstance = HINSTANCE(module.0);
        let wc = WNDCLASSW {
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: HICON::default(),
            hCursor: HCURSOR::default(),
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR(class.as_ptr()),
        };
        let _ = RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        ) else {
            let _ = ready.send(0);
            return;
        };

        if let Some(icon) = create_tray_icon() {
            shared().icon.store(icon.0 as isize, Ordering::SeqCst);
            add_icon(hwnd);
        } else {
            // Fall back to the stock application icon if GDI icon creation fails.
            if let Ok(icon) = windows::Win32::UI::WindowsAndMessaging::LoadIconW(
                None,
                windows::Win32::UI::WindowsAndMessaging::IDI_APPLICATION,
            ) {
                shared().icon.store(icon.0 as isize, Ordering::SeqCst);
            }
            add_icon(hwnd);
        }

        let _ = ready.send(hwnd.0 as isize);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe fn fill_icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let icon = shared().icon.load(Ordering::SeqCst) as *mut c_void;
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: HICON(icon),
        ..Default::default()
    };
    let tip: Vec<u16> = TRAY_TIP.encode_utf16().take(127).collect();
    for (slot, ch) in nid.szTip.iter_mut().zip(tip) {
        *slot = ch;
    }
    nid
}

unsafe fn add_icon(hwnd: HWND) {
    let nid = fill_icon_data(hwnd);
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn remove_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn show_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let show_text = wide("显示主窗口");
    let exit_text = wide("退出");
    let _ = AppendMenuW(menu, MF_STRING, CMD_SHOW, PCWSTR(show_text.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, PCWSTR(exit_text.as_ptr()));
    let mut point = POINT::default();
    let _ = GetCursorPos(&mut point);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
        point.x,
        point.y,
        None,
        hwnd,
        None,
    );
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let sh = shared();
    if msg == WM_TRAY {
        let event = (lparam.0 as u32) & 0xFFFF;
        match event {
            WM_LBUTTONDBLCLK => {
                show_main_window(sh.main_hwnd.load(Ordering::SeqCst));
                sh.pending.fetch_or(PENDING_SHOW, Ordering::SeqCst);
            }
            WM_RBUTTONUP => show_menu(hwnd),
            _ => {}
        }
        return LRESULT(0);
    }
    if msg == WM_COMMAND {
        match wparam.0 & 0xFFFF {
            CMD_SHOW => {
                show_main_window(sh.main_hwnd.load(Ordering::SeqCst));
                sh.pending.fetch_or(PENDING_SHOW, Ordering::SeqCst);
            }
            CMD_EXIT => {
                sh.pending.fetch_or(PENDING_EXIT, Ordering::SeqCst);
            }
            _ => {}
        }
        return LRESULT(0);
    }
    if msg == WM_CLOSE {
        let _ = DestroyWindow(hwnd);
        return LRESULT(0);
    }
    if msg == WM_DESTROY {
        remove_icon(hwnd);
        let icon = sh.icon.swap(0, Ordering::SeqCst) as *mut c_void;
        if !icon.is_null() {
            let _ = DestroyIcon(HICON(icon));
        }
        PostQuitMessage(0);
        return LRESULT(0);
    }
    let taskbar_created = sh.taskbar_created.load(Ordering::SeqCst);
    if taskbar_created != 0 && msg == taskbar_created {
        add_icon(hwnd);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn create_tray_icon() -> Option<HICON> {
    const SIZE: usize = 32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE as i32,
            biHeight: -(SIZE as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    if bits.is_null() {
        let _ = DeleteObject(HGDIOBJ(color.0));
        return None;
    }
    let pixels = std::slice::from_raw_parts_mut(bits as *mut [u8; 4], SIZE * SIZE);
    for (index, pixel) in pixels.iter_mut().enumerate() {
        let x = (index % SIZE) as f32 + 0.5;
        let y = (index / SIZE) as f32 + 0.5;
        let dx = x - 15.5;
        let dy = y - 15.5;
        let distance = (dx * dx + dy * dy).sqrt();
        if distance <= 15.5 {
            // Dark slate disc with a cyan ring and a cyan lightning bolt.
            if distance >= 13.2 {
                *pixel = [0xFF, 0xE5, 0x00, 0xFF];
            } else {
                *pixel = [0x1C, 0x16, 0x13, 0xFF];
            }
        } else {
            *pixel = [0, 0, 0, 0];
        }
    }
    const BOLT: [(f32, f32); 7] = [
        (19.5, 4.0),
        (9.0, 18.0),
        (15.0, 18.0),
        (12.0, 28.0),
        (23.5, 13.5),
        (17.0, 13.5),
        (21.0, 4.0),
    ];
    for (index, pixel) in pixels.iter_mut().enumerate() {
        let x = (index % SIZE) as f32 + 0.5;
        let y = (index / SIZE) as f32 + 0.5;
        if point_in_polygon(x, y, &BOLT) {
            *pixel = [0xFF, 0xE5, 0x00, 0xFF];
        }
    }

    let mask_bits = [0u8; 4 * SIZE];
    let mask = CreateBitmap(
        SIZE as i32,
        SIZE as i32,
        1,
        1,
        Some(mask_bits.as_ptr() as *const c_void),
    );
    let info = ICONINFO {
        fIcon: windows::core::BOOL(1),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: color,
    };
    let icon = CreateIconIndirect(&info).ok();
    let _ = DeleteObject(HGDIOBJ(color.0));
    let _ = DeleteObject(HGDIOBJ(mask.0));
    icon
}

fn point_in_polygon(x: f32, y: f32, points: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = points.len() - 1;
    for i in 0..points.len() {
        let (xi, yi) = points[i];
        let (xj, yj) = points[j];
        if ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}
