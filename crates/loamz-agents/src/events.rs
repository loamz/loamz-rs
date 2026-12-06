use std::pin::Pin;

use eventsource_stream::{EventStreamError, Eventsource};
use futures_util::{Stream, StreamExt};
use reqwest::header::CONTENT_TYPE;

use crate::{ByteStream, Client, Error, ResponseValue, types};

/// One event of a run. Keep the last `id` to carry on from there after a disconnect.
#[derive(Clone, Debug)]
pub struct RunEvent {
    pub id: i64,
    pub event: types::StreamEvent,
}

/// The events of a run, ending after `run.completed` or `run.failed`. A stream that
/// ends before then is an error: resume it with [`Client::resume_run`].
pub type EventStream = Pin<Box<dyn Stream<Item = Result<RunEvent, Error<types::Problem>>> + Send>>;

impl Client {
    /// Says something in a thread and streams the run. The message is sent once and never
    /// retried; if the stream breaks, resume the run (its id is in `run.started`).
    pub async fn stream_message(
        &self,
        workspace: &str,
        thread: &str,
        text: &str,
    ) -> Result<EventStream, Error<types::Problem>> {
        let response = self
            .threads_send_message()
            .ws(workspace)
            .id(thread)
            .body_map(|body| body.text(text))
            .send()
            .await?;
        events(response, None)
    }

    /// Reads a run's events again, or the rest of them: `after` is the last `id` seen.
    pub async fn resume_run(
        &self,
        workspace: &str,
        thread: &str,
        run: &str,
        after: Option<i64>,
    ) -> Result<EventStream, Error<types::Problem>> {
        let mut request = self.threads_run_events().ws(workspace).id(thread).run(run);
        if let Some(after) = after {
            request = request.after(after);
        }
        events(request.send().await?, after)
    }
}

fn protocol<T>(what: &str) -> Result<T, Error<types::Problem>> {
    Err(Error::Custom(format!("event stream: {what}")))
}

fn events(
    response: ResponseValue<ByteStream>,
    after: Option<i64>,
) -> Result<EventStream, Error<types::Problem>> {
    let is_stream = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"));
    if !is_stream {
        return protocol("the server did not answer with text/event-stream");
    }
    let bytes = response.into_inner_stream();
    Ok(Box::pin(async_stream::try_stream! {
        let mut frames = bytes.eventsource();
        let mut last = after;
        while let Some(frame) = frames.next().await {
            let frame = match frame {
                Ok(frame) => frame,
                Err(EventStreamError::Transport(error)) => Err(Error::ResponseBodyError(error))?,
                Err(_) => protocol("malformed frame")?,
            };
            let Ok(id) = frame.id.parse::<i64>() else {
                protocol("a frame has no numeric id")?
            };
            if last.is_some_and(|last| id <= last) {
                protocol("event ids are out of order")?;
            }
            last = Some(id);
            let event = serde_json::from_str::<types::StreamEvent>(&frame.data)
                .map_err(|_| Error::Custom("event stream: unknown event".into()))?;
            let done = matches!(
                event,
                types::StreamEvent::RunCompleted { .. } | types::StreamEvent::RunFailed { .. }
            );
            yield RunEvent { id, event };
            if done {
                return;
            }
        }
        protocol("the stream ended before the run finished")?;
    }))
}
