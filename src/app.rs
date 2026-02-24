use crate::capture::capture_frame;
use crate::dto::ImageWorkerCompareOutput;
use crate::image_worker::ImageWorker;
use crate::log;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::error::Error;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;
use tokio::sync::{mpsc as tokio_mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem},
    Icon, TrayIcon, TrayIconBuilder,
};
use windows::core::{w, Error as WinError, HSTRING};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Console::GetConsoleWindow;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, ShowWindow, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, SW_HIDE,
};
use winit::application::ApplicationHandler;
use winit::event::StartCause;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Deserialize)]
struct WsRequest {
    #[serde(rename = "type")]
    kind: String,
    #[allow(dead_code)]
    #[serde(default)]
    data: serde_json::Value,
}

enum WorkerCmd {
    Compare,
    Clear,
}

enum TrayEvent {
    Menu(MenuEvent),
}

pub async fn run(status_tx: Sender<bool>) -> Result<(), Box<dyn Error + Send + Sync>> {
    let addr = "0.0.0.0:17777";
    let listener = TcpListener::bind(addr).await?;
    log::info(&format!("ws listening on {addr}"));

    let connections = Arc::new(AtomicUsize::new(0));

    loop {
        let (stream, peer) = listener.accept().await?;
        log::info(&format!("client connected: {peer}"));
        let status_tx = status_tx.clone();
        let connections = Arc::clone(&connections);
        let _ = status_tx.send(true);
        connections.fetch_add(1, Ordering::AcqRel);
        tokio::spawn(async move {
            let result = handle_connection(stream).await;
            connections.fetch_sub(1, Ordering::AcqRel);
            if connections.load(Ordering::Acquire) == 0 {
                let _ = status_tx.send(false);
            }
            if let Err(err) = result {
                log::error(&format!("ws connection error: {err}"));
            }
        });
    }
}

async fn handle_connection(
    stream: tokio::net::TcpStream,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let ws_stream = tokio_tungstenite::accept_async(stream).await?;
    let (mut write, mut read) = ws_stream.split();

    let (tx, mut rx) = tokio_mpsc::channel::<Message>(1);
    let (timer_tx, timer_rx) = watch::channel(tokio::time::Instant::now());
    let (cmd_tx, mut cmd_rx) = tokio_mpsc::channel::<WorkerCmd>(1);

    let writer = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if write.send(msg).await.is_err() {
                break;
            }
        }
    });

    let timer_handle = tokio::spawn(run_asr_timer(timer_rx, tx.clone()));
    let worker_handle = tokio::spawn(async move {
        let mut worker = ImageWorker::new();
        while let Some(cmd) = cmd_rx.recv().await {
            match cmd {
                WorkerCmd::Compare => {
                    let t0 = Instant::now();
                    let result = match tokio::task::spawn_blocking(capture_frame).await {
                        Ok(result) => result,
                        Err(err) => {
                            log::error(&format!("capture task failed: {err}"));
                            continue;
                        }
                    };
                    let result = match result {
                        Ok(result) => result,
                        Err(err) => {
                            log::error(&format!("capture failed: {err}"));
                            continue;
                        }
                    };
                    let capture_ms = t0.elapsed().as_millis();
                    let is_extended = result.is_extended;
                    let t1 = Instant::now();
                    match worker.compareImages(result, is_extended) {
                        Ok(Some(output)) => {
                            let compare_ms = t1.elapsed().as_millis();
                            let total_ms = t0.elapsed().as_millis();
                            let resize_ms = worker.last_resize_ms();
                            let encode_ms = worker.last_encode_ms();
                            let meta = to_image_added_payload(&output, is_extended);
                            let payload = serde_json::json!({
                                "type": "image-added",
                                "data": meta
                            });
                            let _ = tx.try_send(Message::Text(payload.to_string().into()));
                            log::info(&format!(
                                "capture: {} ms, resize: {} ms, encode: {} ms, compare: {} ms, total: {} ms",
                                capture_ms, resize_ms, encode_ms, compare_ms, total_ms
                            ));
                        }
                        Ok(None) => {}
                        Err(err) => {
                            log::error(&format!("compare failed: {err}"));
                        }
                    }
                }
                WorkerCmd::Clear => {
                    worker.clear();
                }
            }
        }
    });

    while let Some(msg) = read.next().await {
        let msg = msg?;
        let text = if msg.is_text() {
            msg.into_text()?
        } else {
            continue;
        };
        let req: WsRequest = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => continue,
        };
        log::debug(&format!(
            "ws事件 {:?} : {:?}",
            req.kind.as_str(),
            Instant::now()
        ));
        match req.kind.as_str() {
            "compare" => {
                if cmd_tx.try_send(WorkerCmd::Compare).is_err() {
                    log::debug(&format!("compare队列满，跳过 {:?}", Instant::now()));
                }
            }
            "clear" => {
                let _ = cmd_tx.send(WorkerCmd::Clear).await;
            }
            "clearAsrTimer" => {
                let _ = timer_tx.send(tokio::time::Instant::now());
            }
            _ => {}
        }
    }

    timer_handle.abort();
    worker_handle.abort();
    writer.abort();
    Ok(())
}

async fn run_asr_timer(
    mut rx: watch::Receiver<tokio::time::Instant>,
    tx: tokio_mpsc::Sender<Message>,
) {
    let delay = Duration::from_millis(5 * 60 * 1000);
    loop {
        let start = *rx.borrow();
        let deadline = start + delay;
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|v| v.as_millis())
                    .unwrap_or(0);
                let payload = serde_json::json!({
                    "type": "asr-timeout",
                    "time": now
                });
                let _ = tx.try_send(Message::Text(payload.to_string().into()));
                if rx.changed().await.is_err() {
                    break;
                }
            }
            changed = rx.changed() => {
                if changed.is_err() {
                    break;
                }
            }
        }
    }
}

fn to_image_added_payload(
    output: &ImageWorkerCompareOutput,
    is_extended: bool,
) -> serde_json::Value {
    serde_json::json!({
        "score": output.score,
        "blob": format!("data:image/jpeg;base64,{}", BASE64.encode(&output.blob)),
        "spentTime": output.spent_time,
        "width": output.width,
        "height": output.height,
        "grid": output.grid,
        "isExtended": is_extended
    })
}

pub fn run_tray(status_rx: Receiver<bool>) -> Result<(), Box<dyn Error + Send + Sync>> {
    let event_loop = EventLoop::<TrayEvent>::with_user_event().build()?;

    let menu = Menu::new();
    let version_item = MenuItem::new(&format!("版本号: v{APP_VERSION}"), false, None);
    let open_item = MenuItem::new("调试信息", true, None);
    let exit_item = MenuItem::new("退出", true, None);
    let open_id = open_item.id().clone();
    let exit_id = exit_item.id().clone();
    menu.append(&version_item)?;
    menu.append(&open_item)?;
    menu.append(&exit_item)?;

    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(move |event| {
        let _ = proxy.send_event(TrayEvent::Menu(event));
    }));

    let connected_icon = load_icon(CONNECTED_PNG)?;
    let disconnected_icon = load_icon(DISCONNECTED_PNG)?;

    let tray = TrayIconBuilder::new()
        .with_tooltip("潮汐智能会议")
        .with_menu(Box::new(menu))
        .with_icon(disconnected_icon.clone())
        .build()?;

    let mut app = TrayApp {
        status_rx,
        open_id,
        exit_id,
        tray,
        connected_icon,
        disconnected_icon,
        is_connected: false,
    };

    event_loop.run_app(&mut app)?;
    Ok(())
}

const CONNECTED_PNG: &[u8] = include_bytes!("../assets/icons/connected.png");
const DISCONNECTED_PNG: &[u8] = include_bytes!("../assets/icons/disconnected.png");
const TRAY_TICK_INTERVAL: Duration = Duration::from_millis(100);

fn load_icon(bytes: &[u8]) -> Result<Icon, Box<dyn Error + Send + Sync>> {
    let img = image::load_from_memory(bytes)?.into_rgba8();
    let (w, h) = img.dimensions();
    let rgba = img.into_raw();
    Ok(Icon::from_rgba(rgba, w, h)?)
}

struct TrayApp {
    status_rx: Receiver<bool>,
    open_id: tray_icon::menu::MenuId,
    exit_id: tray_icon::menu::MenuId,
    tray: TrayIcon,
    connected_icon: Icon,
    disconnected_icon: Icon,
    is_connected: bool,
}

impl TrayApp {
    fn set_connected(&mut self, connected: bool) {
        if self.is_connected == connected {
            return;
        }
        self.is_connected = connected;
        let icon = if connected {
            &self.connected_icon
        } else {
            &self.disconnected_icon
        };
        let _ = self.tray.set_icon(Some(icon.clone()));
    }
}

impl ApplicationHandler<TrayEvent> for TrayApp {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, _: StartCause) {
        // Keep a lightweight heartbeat so cross-thread menu/status channels
        // are handled even when the app is idle in tray for a long time.
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + TRAY_TICK_INTERVAL));
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        let mut latest_status = None;
        for _ in 0..64 {
            match self.status_rx.try_recv() {
                Ok(connected) => latest_status = Some(connected),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            }
        }
        if let Some(connected) = latest_status {
            self.set_connected(connected);
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: TrayEvent) {
        match event {
            TrayEvent::Menu(menu_event) => {
                if menu_event.id == self.open_id {
                    log::open_window();
                } else if menu_event.id == self.exit_id {
                    std::process::exit(0);
                }
            }
        }
    }

    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        _event: WindowEvent,
    ) {
    }
}

pub fn ensure_single_instance() -> Result<Option<HANDLE>, Box<dyn Error + Send + Sync>> {
    unsafe {
        let handle = CreateMutexW(None, true, w!("cx_conference_single_instance"))?;
        let last = WinError::from_win32();
        if last.code() == ERROR_ALREADY_EXISTS.to_hresult() {
            MessageBoxW(
                None,
                w!("程序已在运行"),
                w!("cx_conference"),
                MB_OK | MB_ICONWARNING,
            );
            let _ = CloseHandle(handle);
            return Ok(None);
        }
        Ok(Some(handle))
    }
}

pub fn show_info(message: &str) {
    let msg = HSTRING::from(message);
    unsafe {
        MessageBoxW(None, &msg, w!("cx_conference"), MB_OK | MB_ICONINFORMATION);
    }
}

pub fn show_error(message: &str) {
    let msg = HSTRING::from(message);
    unsafe {
        MessageBoxW(None, &msg, w!("cx_conference"), MB_OK | MB_ICONERROR);
    }
}

pub fn hide_console() {
    unsafe {
        let hwnd = GetConsoleWindow();
        if hwnd.0 != 0 {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}
