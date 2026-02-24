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
    SetForegroundWindow, SetWindowTextW, ShowWindow, TranslateMessage, BM_GETCHECK, BM_SETCHECK,
    BN_CLICKED, BS_AUTOCHECKBOX, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, ES_AUTOVSCROLL,
    ES_MULTILINE, ES_READONLY, HMENU, MSG, SW_SHOW, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND,
    WM_CREATE, WM_DESTROY, WM_SETFONT, WM_SIZE, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS,
    WS_EX_CLIENTEDGE, WS_OVERLAPPEDWINDOW, WS_VISIBLE, WS_VSCROLL,
};

const MAX_LOG_LINES: usize = 2000;
const WM_APP_UPDATE_LOG: u32 = WM_APP + 1;
const WM_APP_SHOW_WINDOW: u32 = WM_APP + 2;
const SS_GRAYRECT: u32 = 0x00000005;
const ID_INFO_CHECKBOX: isize = 1001;
const ID_ERROR_CHECKBOX: isize = 1002;
const ID_DEBUG_CHECKBOX: isize = 1003;
const FILTER_ROW_HEIGHT: i32 = 28;

struct LogState {
    lines: Vec<String>,
    window_hwnd: Option<HWND>,
    edit_hwnd: Option<HWND>,
    background_hwnd: Option<HWND>,
    label_hwnd: Option<HWND>,
    info_checkbox_hwnd: Option<HWND>,
    error_checkbox_hwnd: Option<HWND>,
    debug_checkbox_hwnd: Option<HWND>,
    opening: bool,
    show_info: bool,
    show_error: bool,
    show_debug: bool,
}

static LOG_STATE: OnceLock<Mutex<LogState>> = OnceLock::new();

fn log_state() -> &'static Mutex<LogState> {
    LOG_STATE.get_or_init(|| {
        Mutex::new(LogState {
            lines: Vec::new(),
            window_hwnd: None,
            edit_hwnd: None,
            background_hwnd: None,
            label_hwnd: None,
            info_checkbox_hwnd: None,
            error_checkbox_hwnd: None,
            debug_checkbox_hwnd: None,
            opening: false,
            show_info: true,
            show_error: true,
            show_debug: false,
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
    let existing_hwnd = {
        let state = log_state().lock().expect("log state lock");
        state.window_hwnd
    };

    if let Some(hwnd) = existing_hwnd {
        if unsafe { IsWindow(hwnd).as_bool() } {
            unsafe {
                let _ = PostMessageW(hwnd, WM_APP_SHOW_WINDOW, WPARAM(0), LPARAM(0));
            }
            return;
        }

        let mut state = log_state().lock().expect("log state lock");
        if state.window_hwnd == Some(hwnd) {
            state.window_hwnd = None;
            state.edit_hwnd = None;
            state.background_hwnd = None;
            state.label_hwnd = None;
            state.info_checkbox_hwnd = None;
            state.error_checkbox_hwnd = None;
            state.debug_checkbox_hwnd = None;
        }
    }

    let should_spawn = {
        let mut state = log_state().lock().expect("log state lock");
        if state.opening {
            false
        } else {
            state.opening = true;
            true
        }
    };
    if should_spawn {
        thread::spawn(|| {
            run_log_window();
        });
    }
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
            let background_hwnd = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | SS_GRAYRECT as u32),
                0,
                0,
                0,
                0,
                hwnd,
                HMENU(0),
                instance,
                None,
            );
            let edit_hwnd = CreateWindowExW(
                WS_EX_CLIENTEDGE,
                w!("EDIT"),
                w!(""),
                WINDOW_STYLE(
                    WS_CHILD.0
                        | WS_VISIBLE.0
                        | WS_VSCROLL.0
                        | WS_CLIPSIBLINGS.0
                        | ES_MULTILINE as u32
                        | ES_AUTOVSCROLL as u32
                        | ES_READONLY as u32,
                ),
                0,
                FILTER_ROW_HEIGHT,
                0,
                0,
                hwnd,
                HMENU(0),
                instance,
                None,
            );

            let label_hwnd = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("过滤:"),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0),
                8,
                6,
                50,
                FILTER_ROW_HEIGHT - 8,
                hwnd,
                HMENU(0),
                instance,
                None,
            );

            let info_checkbox_hwnd = CreateWindowExW(
                Default::default(),
                w!("BUTTON"),
                w!("INFO"),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | BS_AUTOCHECKBOX as u32),
                60,
                4,
                70,
                FILTER_ROW_HEIGHT - 6,
                hwnd,
                HMENU(ID_INFO_CHECKBOX),
                instance,
                None,
            );

            let error_checkbox_hwnd = CreateWindowExW(
                Default::default(),
                w!("BUTTON"),
                w!("ERROR"),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | BS_AUTOCHECKBOX as u32),
                140,
                4,
                80,
                FILTER_ROW_HEIGHT - 6,
                hwnd,
                HMENU(ID_ERROR_CHECKBOX),
                instance,
                None,
            );

            let debug_checkbox_hwnd = CreateWindowExW(
                Default::default(),
                w!("BUTTON"),
                w!("DEBUG"),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | BS_AUTOCHECKBOX as u32),
                230,
                4,
                90,
                FILTER_ROW_HEIGHT - 6,
                hwnd,
                HMENU(ID_DEBUG_CHECKBOX),
                instance,
                None,
            );

            let font = GetStockObject(DEFAULT_GUI_FONT);
            if label_hwnd.0 != 0 {
                let _ = SendMessageW(label_hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
            }
            if info_checkbox_hwnd.0 != 0 {
                let _ = SendMessageW(
                    info_checkbox_hwnd,
                    WM_SETFONT,
                    WPARAM(font.0 as usize),
                    LPARAM(1),
                );
                let _ = SendMessageW(info_checkbox_hwnd, BM_SETCHECK, WPARAM(1), LPARAM(0));
            }
            if error_checkbox_hwnd.0 != 0 {
                let _ = SendMessageW(
                    error_checkbox_hwnd,
                    WM_SETFONT,
                    WPARAM(font.0 as usize),
                    LPARAM(1),
                );
                let _ = SendMessageW(error_checkbox_hwnd, BM_SETCHECK, WPARAM(1), LPARAM(0));
            }
            if debug_checkbox_hwnd.0 != 0 {
                let _ = SendMessageW(
                    debug_checkbox_hwnd,
                    WM_SETFONT,
                    WPARAM(font.0 as usize),
                    LPARAM(1),
                );
                let _ = SendMessageW(debug_checkbox_hwnd, BM_SETCHECK, WPARAM(0), LPARAM(0));
            }

            if edit_hwnd.0 != 0 {
                let _ = SendMessageW(edit_hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));

                {
                    let mut state = log_state().lock().expect("log state lock");
                    state.edit_hwnd = Some(edit_hwnd);
                    state.background_hwnd = Some(background_hwnd);
                    state.label_hwnd = Some(label_hwnd);
                    state.info_checkbox_hwnd = Some(info_checkbox_hwnd);
                    state.error_checkbox_hwnd = Some(error_checkbox_hwnd);
                    state.debug_checkbox_hwnd = Some(debug_checkbox_hwnd);
                }
                layout_log_controls(hwnd);
                set_edit_text(edit_hwnd);
            }

            LRESULT(0)
        }
        WM_SIZE => {
            layout_log_controls(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as isize;
            let code = ((wparam.0 >> 16) & 0xffff) as u16;
            if (id == ID_INFO_CHECKBOX || id == ID_ERROR_CHECKBOX || id == ID_DEBUG_CHECKBOX)
                && code as u32 == BN_CLICKED
            {
                let edit_hwnd = {
                    let mut state = log_state().lock().expect("log state lock");
                    let show_info = if let Some(info_checkbox_hwnd) = state.info_checkbox_hwnd {
                        unsafe {
                            SendMessageW(info_checkbox_hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0))
                        }
                        .0 != 0
                    } else {
                        false
                    };
                    let show_error = if let Some(error_checkbox_hwnd) = state.error_checkbox_hwnd {
                        unsafe {
                            SendMessageW(error_checkbox_hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0))
                        }
                        .0 != 0
                    } else {
                        false
                    };
                    let show_debug = if let Some(debug_checkbox_hwnd) = state.debug_checkbox_hwnd {
                        unsafe {
                            SendMessageW(debug_checkbox_hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0))
                        }
                        .0 != 0
                    } else {
                        false
                    };
                    state.show_info = show_info;
                    state.show_error = show_error;
                    state.show_debug = show_debug;
                    state.edit_hwnd
                };
                if let Some(edit_hwnd) = edit_hwnd {
                    set_edit_text(edit_hwnd);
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
        WM_APP_SHOW_WINDOW => {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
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
                state.background_hwnd = None;
                state.label_hwnd = None;
                state.info_checkbox_hwnd = None;
                state.error_checkbox_hwnd = None;
                state.debug_checkbox_hwnd = None;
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
        let show_info = state.show_info;
        let show_error = state.show_error;
        let show_debug = state.show_debug;
        state
            .lines
            .iter()
            .rev()
            .filter(|line| {
                if line.starts_with("[INFO]") {
                    return show_info;
                }
                if line.starts_with("[ERROR]") {
                    return show_error;
                }
                if line.starts_with("[debug]") {
                    return show_debug;
                }
                true
            })
            .cloned()
            .collect::<Vec<_>>()
            .join("\r\n")
    };
    let wide = to_wide(&text);
    unsafe {
        let _ = SetWindowTextW(edit_hwnd, PCWSTR(wide.as_ptr()));
    }
}

fn layout_log_controls(hwnd: HWND) {
    let (
        edit_hwnd,
        background_hwnd,
        label_hwnd,
        info_checkbox_hwnd,
        error_checkbox_hwnd,
        debug_checkbox_hwnd,
    ) = {
        let state = log_state().lock().expect("log state lock");
        (
            state.edit_hwnd,
            state.background_hwnd,
            state.label_hwnd,
            state.info_checkbox_hwnd,
            state.error_checkbox_hwnd,
            state.debug_checkbox_hwnd,
        )
    };
    if let Some(edit_hwnd) = edit_hwnd {
        let mut rect = Default::default();
        unsafe {
            if GetClientRect(hwnd, &mut rect).is_ok() {
                let width = rect.right - rect.left;
                let height = rect.bottom - rect.top;
                if let Some(background_hwnd) = background_hwnd {
                    let _ = MoveWindow(background_hwnd, 0, 0, width, FILTER_ROW_HEIGHT, true);
                }
                if let Some(label_hwnd) = label_hwnd {
                    let _ = MoveWindow(label_hwnd, 8, 6, 50, FILTER_ROW_HEIGHT - 8, true);
                }
                if let Some(info_checkbox_hwnd) = info_checkbox_hwnd {
                    let _ = MoveWindow(info_checkbox_hwnd, 60, 4, 70, FILTER_ROW_HEIGHT - 6, true);
                }
                if let Some(error_checkbox_hwnd) = error_checkbox_hwnd {
                    let _ =
                        MoveWindow(error_checkbox_hwnd, 140, 4, 80, FILTER_ROW_HEIGHT - 6, true);
                }
                if let Some(debug_checkbox_hwnd) = debug_checkbox_hwnd {
                    let _ =
                        MoveWindow(debug_checkbox_hwnd, 230, 4, 90, FILTER_ROW_HEIGHT - 6, true);
                }
                let edit_height = (height - FILTER_ROW_HEIGHT).max(0);
                let _ = MoveWindow(edit_hwnd, 0, FILTER_ROW_HEIGHT, width, edit_height, true);
            }
        }
    }
}

fn to_wide(value: &str) -> Vec<u16> {
    OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
