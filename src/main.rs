#![cfg_attr(not(target_os = "windows"), allow(dead_code, unused_imports))]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app;
mod capture;
mod dto;
mod image_worker;
mod log;

#[cfg(target_os = "windows")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _instance = match app::ensure_single_instance()? {
        Some(h) => h,
        None => return Ok(()),
    };
    app::hide_console();
    app::show_info(&format!(
        "已启动并置于托盘区，请返回网页继续下一步\n当前版本: v{}",
        app::APP_VERSION
    ));

    let (status_tx, status_rx) = std::sync::mpsc::channel::<bool>();

    tokio::spawn(async move {
        if let Err(err) = app::run(status_tx).await {
            app::show_error(&format!("服务启动失败: {err}"));
            log::error(&format!("ws server error: {err}"));
        }
    });

    app::run_tray(status_rx)
}

#[cfg(not(target_os = "windows"))]
fn main() {
    println!("This application only supports Windows.");
}
