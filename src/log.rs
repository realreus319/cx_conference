use std::ffi::OsStr;
use std::os::windows::prelude::OsStrExt;
use std::sync::{Mutex, OnceLock};
use std::thread;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    IsWindow, MoveWindow, PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW,
    SetForegroundWindow, SetWindowTextW, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    CW_USEDEFAULT, ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, MSG, WM_APP, WM_CLOSE, WM_CREATE,
    WM_DESTROY, WM_SETFONT, WM_SIZE, WNDCLASSW, WS_CHILD, WS_EX_CLIENTEDGE,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE, WS_VSCROLL, SW_SHOW, WINDOW_STYLE,
};

const MAX_LOG_LINES: usize = 2000;
const WM_APP_UPDATE_LOG: u32 = WM_APP + 1;

struct LogState {
    lines: Vec<String>,
    window_hwnd: Option<HWND>,
    edit_hwnd: Option<HWND>,
    opening: bool,
}

static LOG_STATE: OnceLock<Mutex<LogState>> = OnceLock::new();

fn log_state() -> &'static Mutex<LogState> {
    LOG_STATE.get_or_init(|| {
        Mutex::new(LogState {
            lines: Vec::new(),
            window_hwnd: None,
            edit_hwnd: None,
            opening: false,
        })
    })
}

pub fn info(message: &str) {
    append_log(format!("[INFO] {message}"));
}

pub fn debug(message: &str) {
    append_log(format!("[debug] {message}"));
}

pub fn error(message: &str) {
    append_log(format!("[ERROR] {message}"));
}

pub fn open_window() {
    let mut state = log_state().lock().expect("log state lock");
    if let Some(hwnd) = state.window_hwnd {
        if unsafe { IsWindow(hwnd).as_bool() } {
            unsafe {
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
            }
            return;
        }
        state.window_hwnd = None;
        state.edit_hwnd = None;
    }

    if state.opening {
        return;
    }
    state.opening = true;

    thread::spawn(|| {
        run_log_window();
    });
}

fn append_log(line: String) {
    let mut state = log_state().lock().expect("log state lock");
    state.lines.push(line);
    if state.lines.len() > MAX_LOG_LINES {
        let overflow = state.lines.len() - MAX_LOG_LINES;
        state.lines.drain(0..overflow);
    }
    if let Some(hwnd) = state.window_hwnd {
        unsafe {
            let _ = PostMessageW(hwnd, WM_APP_UPDATE_LOG, WPARAM(0), LPARAM(0));
        }
    }
}

fn run_log_window() {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("cx_conference_log_window");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(log_wnd_proc),
            hInstance: instance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            Default::default(),
            class_name,
            w!("调试信息"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            720,
            480,
            None,
            None,
            instance,
            None,
        );

        if hwnd.0 == 0 {
            let mut state = log_state().lock().expect("log state lock");
            state.opening = false;
            return;
        }

        {
            let mut state = log_state().lock().expect("log state lock");
            state.window_hwnd = Some(hwnd);
            state.opening = false;
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND(0), 0, 0).into() {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn log_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            let edit_hwnd = CreateWindowExW(
                WS_EX_CLIENTEDGE,
                w!("EDIT"),
                w!(""),
                WINDOW_STYLE(
                    WS_CHILD.0
                        | WS_VISIBLE.0
                        | WS_VSCROLL.0
                        | ES_MULTILINE as u32
                        | ES_AUTOVSCROLL as u32
                        | ES_READONLY as u32,
                ),
                0,
                0,
                0,
                0,
                hwnd,
                None,
                instance,
                None,
            );

            if edit_hwnd.0 != 0 {
                let font = GetStockObject(DEFAULT_GUI_FONT);
                let _ = SendMessageW(edit_hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));

                {
                    let mut state = log_state().lock().expect("log state lock");
                    state.edit_hwnd = Some(edit_hwnd);
                }
                set_edit_text(edit_hwnd);
            }

            LRESULT(0)
        }
        WM_SIZE => {
            let edit_hwnd = {
                let state = log_state().lock().expect("log state lock");
                state.edit_hwnd
            };
            if let Some(edit_hwnd) = edit_hwnd {
                let mut rect = Default::default();
                if GetClientRect(hwnd, &mut rect).is_ok() {
                    let width = rect.right - rect.left;
                    let height = rect.bottom - rect.top;
                    let _ = MoveWindow(edit_hwnd, 0, 0, width, height, true);
                }
            }
            LRESULT(0)
        }
        WM_APP_UPDATE_LOG => {
            let edit_hwnd = {
                let state = log_state().lock().expect("log state lock");
                state.edit_hwnd
            };
            if let Some(edit_hwnd) = edit_hwnd {
                set_edit_text(edit_hwnd);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            {
                let mut state = log_state().lock().expect("log state lock");
                state.window_hwnd = None;
                state.edit_hwnd = None;
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn set_edit_text(edit_hwnd: HWND) {
    let text = {
        let state = log_state().lock().expect("log state lock");
        state.lines.iter().rev().cloned().collect::<Vec<_>>().join("\r\n")
    };
    let wide = to_wide(&text);
    unsafe {
        let _ = SetWindowTextW(edit_hwnd, PCWSTR(wide.as_ptr()));
    }
}

fn to_wide(value: &str) -> Vec<u16> {
    OsStr::new(value).encode_wide().chain(std::iter::once(0)).collect()
}
