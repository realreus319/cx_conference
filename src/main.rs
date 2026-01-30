#![cfg_attr(not(target_os = "windows"), allow(dead_code, unused_imports))]

mod capture;
mod dto;
mod image_worker;

#[cfg(target_os = "windows")]
mod app {
    use crate::capture::capture_frame;
    use crate::dto::ImageWorkerCompareOutput;
    use crate::image_worker::ImageWorker;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;
    use futures_util::{SinkExt, StreamExt};
    use serde::Deserialize;
    use std::error::Error;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use tokio::net::TcpListener;
    use tokio::sync::{mpsc, watch};
    use tokio_tungstenite::tungstenite::Message;
    use tray_icon::{
        menu::{Menu, MenuEvent, MenuItem},
        Icon, TrayIconBuilder,
    };
    use windows::core::{w, Error as WinError, HSTRING, HRESULT};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Console::GetConsoleWindow;
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, ShowWindow, MB_ICONERROR, MB_ICONWARNING, MB_OK, SW_HIDE, SW_SHOW,
    };
    use winit::application::ApplicationHandler;
    use winit::event::StartCause;
    use winit::event::WindowEvent;
    use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
    use winit::window::WindowId;

    #[derive(Deserialize)]
    struct WsRequest {
        #[serde(rename = "type")]
        kind: String,
        #[allow(dead_code)]
        #[serde(default)]
        data: serde_json::Value,
    }

    pub async fn run() -> Result<(), Box<dyn Error + Send + Sync>> {
        let addr = "0.0.0.0:17777";
        let listener = TcpListener::bind(addr).await?;
        println!("ws listening on {addr}");

        loop {
            let (stream, peer) = listener.accept().await?;
            println!("client connected: {peer}");
            tokio::spawn(async move {
                if let Err(err) = handle_connection(stream).await {
                    eprintln!("ws connection error: {err}");
                }
            });
        }
    }

    async fn handle_connection(
        stream: tokio::net::TcpStream,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let ws_stream = tokio_tungstenite::accept_async(stream).await?;
        let (mut write, mut read) = ws_stream.split();

        let (tx, mut rx) = mpsc::channel::<Message>(1);
        let (timer_tx, timer_rx) = watch::channel(tokio::time::Instant::now());

        let writer = tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if write.send(msg).await.is_err() {
                    break;
                }
            }
        });

        let timer_handle = tokio::spawn(run_asr_timer(timer_rx, tx.clone()));

        let mut worker = ImageWorker::new();
        let processing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

        while let Some(msg) = read.next().await {
            let msg = msg?;
            let text = if msg.is_text() { msg.into_text()? } else { continue };
            let req: WsRequest = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => continue,
            };

            match req.kind.as_str() {
                "compare" => {
                    let busy = processing.load(std::sync::atomic::Ordering::Acquire);
                    if busy {
                        continue;
                    }
                    processing.store(true, std::sync::atomic::Ordering::Release);
                    let t0 = Instant::now();
                    let result = tokio::task::spawn_blocking(capture_frame).await??;
                    let capture_ms = t0.elapsed().as_millis();
                    let is_extended = result.is_extended;
                    let t1 = Instant::now();
                    if let Some(output) = worker.compareImages(result, is_extended)? {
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
                        println!(
                            "capture: {} ms, resize: {} ms, encode: {} ms, compare: {} ms, total: {} ms",
                            capture_ms, resize_ms, encode_ms, compare_ms, total_ms
                        );
                    }
                    processing.store(false, std::sync::atomic::Ordering::Release);
                }
                "clear" => {
                    worker.clear();
                }
                "clearAsrTimer" => {
                    let _ = timer_tx.send(tokio::time::Instant::now());
                }
                _ => {}
            }
        }

        timer_handle.abort();
        writer.abort();
        Ok(())
    }

    async fn run_asr_timer(
        mut rx: watch::Receiver<tokio::time::Instant>,
        tx: mpsc::Sender<Message>,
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

    pub fn run_tray() -> Result<(), Box<dyn Error + Send + Sync>> {
        let event_loop = EventLoop::builder().build()?;

        let menu = Menu::new();
        let open_item = MenuItem::new("打开", true, None);
        let exit_item = MenuItem::new("退出", true, None);
        menu.append(&open_item)?;
        menu.append(&exit_item)?;

        let icon = build_icon()?;
        let _tray = TrayIconBuilder::new()
            .with_tooltip("cx_conference")
            .with_menu(Box::new(menu))
            .with_icon(icon)
            .build()?;

        let mut app = TrayApp {
            menu_rx: MenuEvent::receiver().clone(),
            open_id: open_item.id().clone(),
            exit_id: exit_item.id().clone(),
        };

        event_loop.run_app(&mut app)?;
        Ok(())
    }

    pub fn ensure_single_instance() -> Result<Option<HANDLE>, Box<dyn Error + Send + Sync>> {
        unsafe {
            let handle = CreateMutexW(None, true, w!("cx_conference_single_instance"))?;
            let last = WinError::from_win32();
            if last.code() == HRESULT::from_win32(ERROR_ALREADY_EXISTS.0) {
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

    fn build_icon() -> Result<Icon, Box<dyn Error + Send + Sync>> {
        let width = 32;
        let height = 32;
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..(width * height) {
            rgba.extend_from_slice(&[0x1f, 0x7a, 0xd8, 0xff]);
        }
        Ok(Icon::from_rgba(rgba, width, height)?)
    }

    struct TrayApp {
        menu_rx: crossbeam_channel::Receiver<MenuEvent>,
        open_id: tray_icon::menu::MenuId,
        exit_id: tray_icon::menu::MenuId,
    }

    impl ApplicationHandler for TrayApp {
        fn new_events(&mut self, event_loop: &ActiveEventLoop, _: StartCause) {
            event_loop.set_control_flow(ControlFlow::Wait);
        }

        fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
            if let Ok(menu_event) = self.menu_rx.try_recv() {
                if menu_event.id == self.open_id {
                    unsafe {
                        let hwnd = GetConsoleWindow();
                        if hwnd.0 != 0 {
                            ShowWindow(hwnd, SW_SHOW);
                        }
                    }
                } else if menu_event.id == self.exit_id {
                    event_loop.exit();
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
}

#[cfg(target_os = "windows")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _instance = match app::ensure_single_instance()? {
        Some(h) => h,
        None => return Ok(()),
    };
    app::hide_console();
    tokio::spawn(async {
        if let Err(err) = app::run().await {
            app::show_error(&format!("服务启动失败: {err}"));
            eprintln!("ws server error: {err}");
        }
    });
    app::run_tray()
}

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("This application only supports Windows.");
}
