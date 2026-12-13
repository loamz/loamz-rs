//! The live stream of a conversation, and following the answer to one message on it.

use std::{pin::Pin, time::Duration};

use eventsource_stream::{EventStreamError, Eventsource};
use futures_util::{Stream, StreamExt};
use reqwest::header::CONTENT_TYPE;

use crate::{ByteStream, Client, Error, ResponseValue, types};

/// How long to wait before taking up a stream that broke.
const PAUSE_BEFORE_RECONNECT: Duration = Duration::from_secs(1);

/// One event of a conversation. Ids go up: keep the last one to go on from there.
#[derive(Clone, Debug)]
pub struct LiveEvent {
    pub id: i64,
    pub event: types::StreamEvent,
}

/// Events of a conversation, as they happen.
pub type LiveStream = Pin<Box<dyn Stream<Item = Result<LiveEvent, Error<types::Problem>>> + Send>>;

impl Client {
    /// Everything that happens in a conversation after the event `after` (or from now on), whoever or whatever made the agent work.
    /// The stream ends when the server ends it; go on with the id of the last event. Events this client does not know are skipped.
    pub async fn live(
        &self,
        workspace: &str,
        session: &str,
        after: Option<i64>,
    ) -> Result<LiveStream, Error<types::Problem>> {
        let mut request = self.sessions_live().ws(workspace).id(session);
        if let Some(after) = after {
            request = request.after(after);
        }
        events(request.send().await?, after)
    }

    /// Says `text` in a conversation and streams what the agent does with it: from `message.taken` of this message until
    /// `run.completed`, `run.waiting` (a person has to decide) or `run.failed`. The message is sent once and never again; a stream
    /// that breaks is taken up again. If the answer ended in the meantime, the last event is `session.changed`: read the conversation
    /// with `sessions_get`. After `message.reset`, forget the text shown so far.
    pub async fn chat(
        &self,
        workspace: &str,
        session: &str,
        text: &str,
    ) -> Result<LiveStream, Error<types::Problem>> {
        let sent = self
            .sessions_send()
            .ws(workspace)
            .id(session)
            .body_map(|body| body.text(text))
            .send()
            .await?
            .into_inner();
        let (client, workspace, session) = (self.clone(), workspace.to_owned(), session.to_owned());
        Ok(Box::pin(async_stream::try_stream! {
            let mut turn = Turn::new(&sent);
            loop {
                match client.live(&workspace, &session, Some(turn.seen)).await {
                    Ok(mut happening) => {
                        while let Some(event) = happening.next().await {
                            let event = match event {
                                Ok(event) => event,
                                Err(error) if is_broken(&error) => break,
                                Err(error) => Err(error)?,
                            };
                            if turn.take(&event) {
                                yield event;
                            }
                            if turn.over {
                                return;
                            }
                            if turn.behind {
                                break;
                            }
                        }
                    }
                    Err(error) if is_broken(&error) => {}
                    Err(error) => Err(error)?,
                }
                tokio::time::sleep(PAUSE_BEFORE_RECONNECT).await;
                let now = client.sessions_get().ws(&workspace).id(&session).send().await?;
                if let Some(end) = turn.look(&now.into_inner()) {
                    yield end;
                    return;
                }
            }
        }))
    }
}

/// Which events of a conversation answer one message, and where to go on when the stream broke.
struct Turn {
    message: String,
    /// `message.taken` of the message has been seen: what follows is its answer.
    taken: bool,
    /// The id of the last event seen.
    seen: i64,
    over: bool,
    /// Some events are gone: the conversation has to be read.
    behind: bool,
}

impl Turn {
    fn new(sent: &types::Accepted) -> Self {
        Self {
            message: sent.id.clone(),
            taken: false,
            seen: sent.live,
            over: false,
            behind: false,
        }
    }

    /// Whether the event belongs to the answer.
    fn take(&mut self, event: &LiveEvent) -> bool {
        self.seen = event.id;
        match &event.event {
            types::StreamEvent::SessionChanged => {
                self.behind = true;
                return false;
            }
            types::StreamEvent::MessageTaken { id, .. } if *id == self.message => self.taken = true,
            _ => {}
        }
        self.over = self.taken && ends_the_turn(&event.event);
        self.taken
    }

    /// After a break: goes on while the agent still works, or says with `session.changed` that the rest is in the conversation.
    fn look(&mut self, now: &types::SessionDetail) -> Option<LiveEvent> {
        self.behind = false;
        if matches!(
            now.state,
            types::SessionState::Queued | types::SessionState::Working
        ) {
            let read = |m: &types::MessageView| m.id == self.message && !m.unread;
            self.taken |= now.messages.iter().any(read);
            return None;
        }
        self.over = true;
        Some(LiveEvent {
            id: now.live,
            event: types::StreamEvent::SessionChanged,
        })
    }
}

fn ends_the_turn(event: &types::StreamEvent) -> bool {
    matches!(
        event,
        types::StreamEvent::RunCompleted { .. }
            | types::StreamEvent::RunWaiting
            | types::StreamEvent::RunFailed { .. }
    )
}

/// The connection was lost or the server was away for a moment: taken up again, not given up.
fn is_broken(error: &Error<types::Problem>) -> bool {
    match error {
        Error::CommunicationError(_) | Error::ResponseBodyError(_) => true,
        Error::ErrorResponse(problem) => problem.status() == 503,
        _ => false,
    }
}

fn protocol<T>(what: &str) -> Result<T, Error<types::Problem>> {
    Err(Error::Custom(format!("event stream: {what}")))
}

fn events(
    response: ResponseValue<ByteStream>,
    after: Option<i64>,
) -> Result<LiveStream, Error<types::Problem>> {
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
            // A kind of event that came after this client was made is not an error.
            if let Ok(event) = serde_json::from_str::<types::StreamEvent>(&frame.data) {
                yield LiveEvent { id, event };
            }
        }
    }))
}
