#![cfg_attr(not(target_os = "windows"), allow(dead_code, unused_imports))]

#[cfg(target_os = "windows")]
mod app {
    use futures_util::{SinkExt, StreamExt};
    use screenshots::Screen;
    use serde::Deserialize;
    use std::error::Error;
    use std::thread::sleep;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use tokio::net::TcpListener;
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

    use fast_image_resize as fir;
    use fast_image_resize::images::Image;
    use jpeg_encoder::{ColorType, Encoder};
    use scrap::{Capturer, Display};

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

    async fn handle_connection(
        stream: tokio::net::TcpStream,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let ws_stream = tokio_tungstenite::accept_async(stream).await?;
        let (mut write, mut read) = ws_stream.split();

        while let Some(msg) = read.next().await {
            let msg = msg?;
            let text = if msg.is_text() { msg.into_text()? } else { continue };

            let req: WsRequest = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => continue,
            };

            if req.kind == "compare" {
                println!("ws compare request");
                let start = Instant::now();
                let (bytes, timings, _) = tokio::task::spawn_blocking(capture_jpeg_scaled)
                    .await??;
                let byte_len = bytes.len();
                write.send(Message::Binary(bytes.into())).await?;
                let total_ms = start.elapsed().as_millis();
                println!(
                    "capture: {} ms, resize: {} ms, encode: {} ms, total: {} ms, bytes: {}",
                    timings.capture_ms,
                    timings.resize_ms,
                    timings.encode_ms,
                    total_ms,
                    byte_len
                );
            }
        }

        Ok(())
    }

    struct CaptureTimings {
        capture_ms: u128,
        resize_ms: u128,
        encode_ms: u128,
    }

    struct ScreenInfo {
        id: u32,
        width: u32,
        height: u32,
        x: i32,
        y: i32,
    }

    fn capture_jpeg_scaled(
    ) -> Result<(Vec<u8>, CaptureTimings, ScreenInfo), Box<dyn Error + Send + Sync>> {
        match capture_dxgi() {
            Ok(result) => Ok(result),
            Err(err) => {
                println!("dxgi capture failed, fallback to gdi: {err}");
                capture_gdi()
            }
        }
    }

    fn capture_dxgi(
    ) -> Result<(Vec<u8>, CaptureTimings, ScreenInfo), Box<dyn Error + Send + Sync>> {
        let mut displays = Display::all()?;
        if displays.is_empty() {
            return Err("no displays found".into());
        }
        let (display, index) = if displays.len() > 1 {
            (displays.remove(1), 1)
        } else {
            (displays.remove(0), 0)
        };

        let width = display.width() as u32;
        let height = display.height() as u32;
        let info = ScreenInfo {
            id: index,
            width,
            height,
            x: 0,
            y: 0,
        };
        println!(
            "selected screen (dxgi) id={} size={}x{} origin=({}, {})",
            info.id, info.width, info.height, info.x, info.y
        );

        let mut capturer = Capturer::new(display)?;
        let t0 = Instant::now();
        let frame = loop {
            match capturer.frame() {
                Ok(frame) => break frame,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    sleep(Duration::from_millis(5));
                    continue;
                }
                Err(err) => return Err(Box::new(err)),
            }
        };
        let capture_ms = t0.elapsed().as_millis();

        let stride = frame.len() / height as usize;
        let mut rgb = vec![0u8; (width * height * 3) as usize];
        for y in 0..height as usize {
            let row = &frame[y * stride..y * stride + (width as usize * 4)];
            let mut dst = &mut rgb[y * width as usize * 3..(y + 1) * width as usize * 3];
            for x in 0..width as usize {
                let i = x * 4;
                let b = row[i];
                let g = row[i + 1];
                let r = row[i + 2];
                dst[0] = r;
                dst[1] = g;
                dst[2] = b;
                dst = &mut dst[3..];
            }
        }

        let (rgb, out_w, out_h, resize_ms) = resize_rgb(rgb, width, height)?;
        let (bytes, encode_ms) = encode_jpeg(rgb, out_w, out_h, 90)?;

        let file_path = save_capture(&bytes, &info)?;
        println!("saved capture: {}", file_path.display());

        Ok((
            bytes,
            CaptureTimings {
                capture_ms,
                resize_ms,
                encode_ms,
            },
            info,
        ))
    }

    fn capture_gdi(
    ) -> Result<(Vec<u8>, CaptureTimings, ScreenInfo), Box<dyn Error + Send + Sync>> {
        let screens = Screen::all()?;
        if screens.is_empty() {
            return Err("no screens detected".into());
        }
        let target = if screens.len() > 1 { &screens[1] } else { &screens[0] };

        let info = ScreenInfo {
            id: target.display_info.id,
            width: target.display_info.width,
            height: target.display_info.height,
            x: target.display_info.x,
            y: target.display_info.y,
        };
        println!(
            "selected screen (gdi) id={} size={}x{} origin=({}, {})",
            info.id, info.width, info.height, info.x, info.y
        );

        let t0 = Instant::now();
        let image = target.capture()?;
        let capture_ms = t0.elapsed().as_millis();

        let mut rgb = vec![0u8; (info.width * info.height * 3) as usize];
        for (i, px) in image.pixels().enumerate() {
            let base = i * 3;
            rgb[base] = px[0];
            rgb[base + 1] = px[1];
            rgb[base + 2] = px[2];
        }

        let (rgb, out_w, out_h, resize_ms) = resize_rgb(rgb, info.width, info.height)?;
        let (bytes, encode_ms) = encode_jpeg(rgb, out_w, out_h, 90)?;

        let file_path = save_capture(&bytes, &info)?;
        println!("saved capture: {}", file_path.display());

        Ok((
            bytes,
            CaptureTimings {
                capture_ms,
                resize_ms,
                encode_ms,
            },
            info,
        ))
    }

    fn resize_rgb(
        rgb: Vec<u8>,
        width: u32,
        height: u32,
    ) -> Result<(Vec<u8>, u32, u32, u128), Box<dyn Error + Send + Sync>> {
        let short = width.min(height);
        if short <= 1080 {
            return Ok((rgb, width, height, 0));
        }
        let scale = 1080.0 / short as f32;
        let new_w = (width as f32 * scale).round() as u32;
        let new_h = (height as f32 * scale).round() as u32;

        let t0 = Instant::now();
        let src = Image::from_vec_u8(width, height, rgb, fir::PixelType::U8x3)?;
        let mut dst = Image::new(new_w, new_h, fir::PixelType::U8x3);
        let mut resizer = fir::Resizer::new();
        let options = fir::ResizeOptions::new()
            .resize_alg(fir::ResizeAlg::Interpolation(fir::FilterType::Bilinear));
        resizer.resize(&src, &mut dst, Some(&options))?;
        let resize_ms = t0.elapsed().as_millis();

        Ok((dst.buffer().to_vec(), new_w, new_h, resize_ms))
    }

    fn encode_jpeg(
        rgb: Vec<u8>,
        width: u32,
        height: u32,
        quality: u8,
    ) -> Result<(Vec<u8>, u128), Box<dyn Error + Send + Sync>> {
        let t0 = Instant::now();
        let mut out = Vec::new();
        let encoder = Encoder::new(&mut out, quality);
        encoder.encode(&rgb, width as u16, height as u16, ColorType::Rgb)?;
        let encode_ms = t0.elapsed().as_millis();
        Ok((out, encode_ms))
    }

    fn save_capture(
        bytes: &[u8],
        info: &ScreenInfo,
    ) -> Result<std::path::PathBuf, Box<dyn Error + Send + Sync>> {
        let dir = std::path::Path::new("captures");
        std::fs::create_dir_all(dir)?;
        let ts = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let file_path = dir.join(format!(
            "capture_{ts}_id{}_{}x{}_{}x{}.jpg",
            info.id, info.width, info.height, info.x, info.y
        ));
        std::fs::write(&file_path, bytes)?;
        Ok(file_path)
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
