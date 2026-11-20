#[cfg(unix)]
use futures::future::{self, Either, FutureExt};
use log::info;
use std::io;
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};

/// Create a monitor future for signals
///
/// It will exit when received `SIGTERM` or `SIGINT` (Unix) / ctrl-c (Windows).
pub async fn create_signal_monitor() -> io::Result<()> {
  // Windows 形态（2026-11-20 补配）：tokio::signal::unix 模块在 win32 整体
  // cfg 关闭（"configured out"）——ctrl_c 为等价优雅关闭通道（同 utils.rs
  // cfg 双分支范式）；console ctrl-break/close 由缺省处理兜底。
  #[cfg(unix)]
  {
    let mut sigterm = signal(SignalKind::terminate())?;
    let mut sigint = signal(SignalKind::interrupt())?;

    let signal_name = match future::select(sigterm.recv().boxed(), sigint.recv().boxed()).await {
      Either::Left(..) => "SIGTERM",
      Either::Right(..) => "SIGINT",
    };
    info!("received {}, exiting", signal_name);
  }

  #[cfg(not(unix))]
  {
    tokio::signal::ctrl_c().await?;
    info!("received ctrl-c, exiting");
  }

  Ok(())
}
