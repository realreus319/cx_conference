#![cfg_attr(not(target_os = "windows"), allow(dead_code, unused_imports))]

mod app;
mod capture;
mod dto;
mod image_worker;

#[cfg(target_os = "windows")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _instance = match app::ensure_single_instance()? {
        Some(h) => h,
        None => return Ok(()),
    };
    app::hide_console();

    let (status_tx, status_rx) = std::sync::mpsc::channel::<bool>();

    tokio::spawn(async move {
        if let Err(err) = app::run(status_tx).await {
            app::show_error(&format!("服务启动失败: {err}"));
            eprintln!("ws server error: {err}");
        }
    });

    app::run_tray(status_rx)
}

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("This application only supports Windows.");
}
