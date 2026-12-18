use rustnet::microsoft::extensions::hosting::*;
use rustnet::microsoft::extensions::logging::*;
use rustnet::prelude::*;
use std::sync::Arc;
use std::time::Duration;

#[derive(Injectable)]
pub struct Worker {
    logger: Logger<Worker>,
    #[inject(default)]
    base: BackgroundServiceBase,
}

impl BackgroundService for Worker {
    fn base(&self) -> &BackgroundServiceBase {
        &self.base
    }

    async fn execute_async(self: Arc<Self>, stopping_token: CancellationToken) -> rustnet::system::Result<()> {
        while !stopping_token.is_cancellation_requested() {
            log_information!(self.logger, "Worker running at: {Time}", DateTimeOffset::now());
            if Task::delay_with_token(Duration::from_secs(1), &stopping_token).await.is_err() {
                break;
            }
        }
        Ok(())
    }
}
