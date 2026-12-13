//! Talks to a published agent. `LOAMZ_URL` and `LOAMZ_TOKEN` (or `LOAMZ_TOKEN_FILE`) say
//! where and as whom; pass the workspace id, the agent id and a prompt.

use std::{
    env,
    error::Error,
    io::{self, Write},
};

use futures_util::StreamExt;
use loamz::agents::{Client, types::StreamEvent};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let (Some(workspace), Some(agent)) = (args.next(), args.next()) else {
        return Err("usage: chat WORKSPACE AGENT [PROMPT]".into());
    };
    let prompt = args
        .next()
        .unwrap_or_else(|| "Say hello from Loamz.".into());

    let client = Client::from_env()?;
    let session = client
        .sessions_create()
        .ws(&workspace)
        .body_map(|body| body.agent_id(agent))
        .send()
        .await?;
    let mut events = client.chat(&workspace, &session.id, &prompt).await?;
    let mut stdout = io::stdout().lock();
    while let Some(event) = events.next().await {
        match event?.event {
            StreamEvent::MessageDelta { text } => {
                write!(stdout, "{text}")?;
                stdout.flush()?;
            }
            StreamEvent::RunCompleted { .. } => {
                writeln!(stdout)?;
                return Ok(());
            }
            StreamEvent::RunWaiting => return Err("the agent waits for a person to decide".into()),
            StreamEvent::RunFailed { reason } => return Err(reason.into()),
            StreamEvent::SessionChanged => {
                return Err("the answer ended while the stream was away".into());
            }
            _ => {}
        }
    }
    Err("the stream ended without an answer".into())
}
