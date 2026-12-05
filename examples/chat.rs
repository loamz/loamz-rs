use std::{
    env,
    error::Error,
    io::{self, Write},
};

use futures_util::StreamExt;
use loamz::{
    Client,
    agents::{EventKind, models::NewThread},
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let agent = env::args()
        .nth(1)
        .or_else(|| env::var("LOAMZ_AGENT_ID").ok())
        .ok_or("set LOAMZ_AGENT_ID or pass an agent ID as the first argument")?;
    let prompt = env::args()
        .nth(2)
        .unwrap_or_else(|| "Say hello from Loamz.".into());
    let client = Client::from_env()?.agents;
    let thread = client
        .threads_create(NewThread {
            agent_id: Some(Some(agent)),
            ..NewThread::default()
        })
        .await?;
    let mut events = client.threads_send_message(&thread.id, prompt).await?;
    let mut stdout = io::stdout().lock();
    let mut printed = false;
    while let Some(event) = events.next().await {
        match event?.kind {
            EventKind::MessageDelta { text } => {
                write!(stdout, "{text}")?;
                stdout.flush()?;
                printed = true;
            }
            EventKind::RunCompleted { text, .. } => {
                if !printed {
                    write!(stdout, "{text}")?;
                }
                writeln!(stdout)?;
                return Ok(());
            }
            EventKind::RunFailed { reason } => return Err(reason.into()),
            _ => {}
        }
    }
    Err("run ended without a terminal event".into())
}
