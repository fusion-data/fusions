mod init_tracing;
mod utils;

use async_trait::async_trait;
pub use init_tracing::{TracingGuards, init_subscribers};
pub use utils::*;

use crate::{application::ApplicationBuilder, plugin::Plugin};

#[cfg(feature = "with-tracing")]
pub struct TracingPlugin;

#[cfg(feature = "with-tracing")]
#[async_trait]
impl Plugin for TracingPlugin {
  async fn build(&self, app: &mut ApplicationBuilder) {
    let guard = init_subscribers(&app.get_fusion_config()).unwrap();

    // The global Application is never dropped. Drain the writer explicitly on shutdown.
    app.add_shutdown_hook(move |_| {
      Box::new(async move {
        drop(guard);
        Ok("tracing".to_owned())
      })
    });
  }
}
