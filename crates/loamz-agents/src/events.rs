use std::pin::Pin;

use eventsource_stream::Eventsource;
use futures_util::{Stream, StreamExt};
use reqwest::{Response, header::CONTENT_TYPE};
use serde::Deserialize;

use crate::Error;

/// A durable run event. Keep the last ID to resume after a connection drops.
#[derive(Debug, Deserialize)]
pub struct Event {
    #[serde(skip)]
    pub id: i64,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub enum EventKind {
    #[serde(rename = "run.started")]
    RunStarted { run_id: String, model: String },
    #[serde(rename = "message.delta")]
    MessageDelta { text: String },
    #[serde(rename = "tool.started")]
    ToolStarted {
        id: String,
        name: String,
        arguments: serde_json::Value,
    },
    #[serde(rename = "tool.finished")]
    ToolFinished {
        id: String,
        name: String,
        ok: bool,
        output: String,
    },
    #[serde(rename = "run.completed")]
    RunCompleted {
        text: String,
        input_tokens: i64,
        output_tokens: i64,
    },
    #[serde(rename = "run.failed")]
    RunFailed { reason: String },
}

pub type EventStream = Pin<Box<dyn Stream<Item = Result<Event, Error>> + Send>>;

pub(crate) fn events(response: Response, after: Option<i64>) -> Result<EventStream, Error> {
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    if !response.status().is_success()
        || !content_type.is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"))
        })
    {
        return Err(Error::Protocol("expected an event stream"));
    }
    Ok(Box::pin(async_stream::try_stream! {
        let mut stream = response.bytes_stream().eventsource();
        let mut last_id = after;
        while let Some(frame) = stream.next().await {
            let frame = match frame {
                Ok(frame) => frame,
                Err(eventsource_stream::EventStreamError::Transport(error)) => Err(Error::from(error))?,
                Err(_) => Err(Error::Protocol("invalid event stream"))?,
            };
            let id = frame.id.parse::<i64>().map_err(|_| Error::Protocol("missing or invalid event ID"))?;
            if id < 0 || last_id.is_some_and(|last| id <= last) {
                Err(Error::Protocol("event IDs are out of order"))?;
            }
            last_id = Some(id);
            let mut event = serde_json::from_str::<Event>(&frame.data)?;
            event.id = id;
            let terminal = matches!(event.kind, EventKind::RunCompleted { .. } | EventKind::RunFailed { .. });
            yield event;
            if terminal {
                return;
            }
        }
        Err(Error::Protocol("event stream ended before the run finished"))?;
    }))
}
