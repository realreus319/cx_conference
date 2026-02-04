use crate::image_worker::Frame;
use crate::log;
use scrap::{Capturer, Display};
use screenshots::Screen;
use std::cell::RefCell;
use std::error::Error;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

pub fn capture_frame() -> Result<Frame, Box<dyn Error + Send + Sync>> {
    match capture_dxgi_reuse() {
        Ok(frame) => Ok(frame),
        Err(err) => {
            log::error(&format!("dxgi capture failed, fallback to gdi: {err}"));
            capture_gdi()
        }
    }
}

type CaptureError = Box<dyn Error + Send + Sync>;

fn err(msg: &'static str) -> CaptureError {
    Box::new(std::io::Error::new(std::io::ErrorKind::Other, msg))
}

struct DxgiState {
    capturer: Capturer,
    width: u32,
    height: u32,
    is_extended: bool,
    last_frame: Option<Frame>,
}

thread_local! {
    static DXGI_STATE: RefCell<Option<DxgiState>> = RefCell::new(None);
}

fn capture_dxgi_reuse() -> Result<Frame, Box<dyn Error + Send + Sync>> {
    DXGI_STATE.with(|cell| {
        let mut state = cell.borrow_mut();
        if state.is_none() {
            let mut displays = Display::all().map_err(|e| -> CaptureError { Box::new(e) })?;
            if displays.is_empty() {
                return Err(err("no displays found"));
            }
            let is_extended = displays.len() > 1;
            let display = if displays.len() > 1 {
                displays.remove(1)
            } else {
                displays.remove(0)
            };
            let width = display.width() as u32;
            let height = display.height() as u32;
            let capturer = Capturer::new(display)?;
            *state = Some(DxgiState {
                capturer,
                width,
                height,
                is_extended,
                last_frame: None,
            });
        }

        let state = state.as_mut().ok_or_else(|| err("dxgi state not initialized"))?;
        let width = state.width;
        let height = state.height;

        let frame = loop {
            match state.capturer.frame() {
                Ok(frame) => break frame,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    if let Some(last) = state.last_frame.clone() {
                        return Ok(last);
                    }
                    sleep(Duration::from_millis(5));
                    continue;
                }
                Err(err) => return Err(Box::new(err)),
            }
        };

        if frame.len() < (width as usize * height as usize * 4) {
            return Err(err("dxgi frame size mismatch"));
        }

        let stride = frame.len() / height as usize;
        if stride < width as usize * 4 {
            return Err(err("dxgi stride too small"));
        }

        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for y in 0..height as usize {
            let row = &frame[y * stride..y * stride + (width as usize * 4)];
            let mut dst = &mut rgba[y * width as usize * 4..(y + 1) * width as usize * 4];
            for x in 0..width as usize {
                let i = x * 4;
                let b = row[i];
                let g = row[i + 1];
                let r = row[i + 2];
                dst[0] = r;
                dst[1] = g;
                dst[2] = b;
                dst[3] = 255;
                dst = &mut dst[4..];
            }
        }

        let frame = Frame {
            rgba: Arc::new(rgba),
            width,
            height,
            is_extended: state.is_extended,
        };
        state.last_frame = Some(frame.clone());
        Ok(frame)
    })
}

fn capture_gdi() -> Result<Frame, Box<dyn Error + Send + Sync>> {
    let screens = Screen::all()?;
    if screens.is_empty() {
        return Err("no screens detected".into());
    }
    let target = if screens.len() > 1 { &screens[1] } else { &screens[0] };
    let image = target.capture()?;
    let width = image.width();
    let height = image.height();
    let rgba = Arc::new(image.into_raw());

    let is_extended = Screen::all().map(|v| v.len() > 1).unwrap_or(false);
    Ok(Frame {
        rgba,
        width,
        height,
        is_extended,
    })
}
