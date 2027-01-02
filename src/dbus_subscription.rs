// SPDX-License-Identifier: GPL-3.0-only
//! Settle registration on the caller's existing zbus connection. No bus,
//! listener loop, service name, or new executor belongs to this helper.
use futures_lite::Stream;
use std::{
    future::{Future, poll_fn},
    pin::Pin,
    task::{Context, Poll},
};
use zbus::{Connection, MatchRule, Message, MessageStream};

const SETUP_DRAIN_BUDGET: usize = 32;

/// Drain only a bounded number of ready events per poll. True means this
/// stream returned Pending; false means it exhausted this turn's budget.
/// The caller must always poll its pending setup work, even if a stream
/// is continuously ready. Never certify a completed setup while this
/// budget is exhausted, or discard a locally observed terminal event.
pub(crate) fn drain_ready_setup(
    installed: &mut MessageStream,
    cx: &mut Context<'_>,
    mut accept: impl FnMut(&Message) -> bool,
) -> zbus::Result<bool> {
    for _ in 0..SETUP_DRAIN_BUDGET {
        match Pin::new(&mut *installed).poll_next(cx) {
            Poll::Ready(Some(Ok(message))) if accept(&message) => {}
            Poll::Ready(Some(Err(error))) => return Err(error),
            Poll::Ready(_) => {
                return Err(zbus::Error::Failure("subscription owner retired".into()));
            }
            Poll::Pending => return Ok(true),
        }
    }
    Ok(false)
}

/// zbus 5.19 registers AddMatch before returning a MessageStream. Dropping
/// the registration future after AddMatch was sent but before its stream
/// exists can leave that registration on a shared, still-live bus.
///
/// Finish the one already-started registration on that connection's own
/// existing executor. A canceled foreground waiter drops the completed
/// stream (including a result already queued in the channel), so its normal
/// zbus RAII deregistration runs. No second reader loop or application
/// owner is started. This does not change the connection's timeout policy.
pub(crate) async fn subscribe_settled(
    connection: &Connection,
    rule: MatchRule<'_>,
    max_queued: usize,
) -> zbus::Result<MessageStream> {
    let rule = rule.into_owned();
    let bus = connection.clone();
    let (done, result) = async_channel::bounded(1);
    connection
        .executor()
        .spawn(
            async move {
                if done.is_closed() {
                    return;
                }
                let stream = MessageStream::for_match_rule(rule, &bus, Some(max_queued)).await;
                // If the observer retired meanwhile, dropping SendError
                // also drops the actual MessageStream and registration.
                let _ = done.send(stream).await;
            },
            "Lawn shared bus subscription registration",
        )
        .detach();
    result
        .recv()
        .await
        .map_err(|_| zbus::Error::Failure("subscription registration ended".into()))?
}

/// A prior bounded stream is already active while the next AddMatch
/// settles. Keep it polled so signal backpressure cannot stall the same
/// connection's registration reply. The actual owner's caller decides
/// which pre-read events are terminal. This does not create a watcher.
pub(crate) async fn subscribe_draining(
    connection: &Connection,
    rule: MatchRule<'_>,
    max_queued: usize,
    installed: &mut MessageStream,
    mut accept: impl FnMut(&Message) -> bool,
) -> zbus::Result<MessageStream> {
    let setup = subscribe_settled(connection, rule, max_queued);
    futures_lite::pin!(setup);
    poll_fn(|cx| {
        let drained = match drain_ready_setup(installed, cx, &mut accept) {
            Ok(drained) => drained,
            Err(error) => return Poll::Ready(Err(error)),
        };
        match setup.as_mut().poll(cx) {
            // Recheck the earlier stream after the completed registration
            // reply as well. Both drains are individually bounded, and a
            // locally ready terminal owner edge wins over setup success.
            Poll::Ready(Ok(stream)) if drained => Poll::Ready(
                drain_ready_setup(installed, cx, &mut accept).and_then(|drained| {
                    if drained {
                        Ok(stream)
                    } else {
                        Err(zbus::Error::Failure(
                            "subscription setup event budget exhausted".into(),
                        ))
                    }
                }),
            ),
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Ready(Ok(_stream)) => {
                // Conservative failure: events could remain queued, so do
                // not publish this setup. The stream's drop removes its match.
                Poll::Ready(Err(zbus::Error::Failure(
                    "subscription setup event budget exhausted".into(),
                )))
            }
            Poll::Pending => {
                if !drained {
                    // We consumed the turn's allowance without polling a
                    // Pending stream. Arrange another bounded drain turn.
                    cx.waker().wake_by_ref();
                }
                Poll::Pending
            }
        }
    })
    .await
}
