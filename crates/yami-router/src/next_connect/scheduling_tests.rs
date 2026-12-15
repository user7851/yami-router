use std::future::poll_fn;

use http_body::{Body as HttpBody, Frame};
use tokio_stream::StreamExt;
use tonic::{
    Code,
    codec::{DecodeBuf, Decoder},
    codegen::Bytes,
};

use super::*;

struct Burst(Option<Bytes>);

impl HttpBody for Burst {
    type Data = Bytes;
    type Error = Status;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Status>>> {
        match self.0.take() {
            Some(bytes) => Poll::Ready(Some(Ok(Frame::data(bytes)))),
            None => Poll::Pending, // Keep the request stream open while reading replies.
        }
    }
}

struct ClientDecoder;

impl Decoder for ClientDecoder {
    type Item = wire::ClientFrame;
    type Error = Status;

    fn decode(&mut self, buf: &mut DecodeBuf<'_>) -> Result<Option<Self::Item>, Status> {
        wire::ClientFrame::decode(buf)
            .map(Some)
            .map_err(|_| Status::invalid_argument("invalid fixture"))
    }
}

#[tokio::test]
async fn full_small_queue_gives_ready_responses_a_turn() {
    const TOKEN: &str = "test-only-token-for-wake-control-0000";
    // One slot, one lookahead, the small queue, and one frame that needs space.
    let last_id = 1 + (SMALL_QUEUE + 3) as u64;
    let mut encoded = Vec::new();
    for id in 2..=last_id {
        let frame = wire::ClientFrame {
            request_id: id,
            body: Some(Input::Cancel(wire::Cancel { target_id: 1 })),
        };
        encoded.push(0);
        encoded.extend((frame.encoded_len() as u32).to_be_bytes());
        frame.encode(&mut encoded).unwrap();
    }
    let body = Bytes::from(encoded);

    for held in [false, true] {
        let router = NextRouter::new(
            BTreeMap::from([("shared".into(), TOKEN.into())]),
            BTreeMap::from([("shared".into(), Access::owner())]),
            1024,
            TRANSFER_IDLE,
        );
        let (small, small_rx) = mpsc::channel(SMALL_QUEUE);
        let (out, out_rx) = mpsc::channel(1);
        let (stop, mut stopped) = watch::channel(None);
        let (accepted, _) = router
            .owner
            .lock()
            .unwrap()
            .admit(
                wire::Hello {
                    participant: "shared".into(),
                    token: TOKEN.into(),
                },
                small,
                stop.clone(),
            )
            .unwrap();
        let mut responses = Responses {
            out: out_rx,
            stop: Some(Box::pin(async move {
                stopped
                    .wait_for(|status| status.is_some())
                    .await
                    .ok()
                    .and_then(|status| status.clone())
            })),
            ended: false,
        };
        let incoming = Streaming::new_request(ClientDecoder, Burst(Some(body.clone())), None, None);
        let mut driver =
            Box::pin(Connection::new(router.clone(), accepted).run(incoming, small_rx, out, stop));
        if held {
            tokio::time::timeout(Duration::from_secs(5), &mut driver)
                .await
                .unwrap();
            assert_eq!(
                responses.next().await.unwrap().unwrap_err().code(),
                Code::ResourceExhausted
            );
            assert!(responses.next().await.is_none());
        } else {
            // Pin the schedule: register the consumer first, run one driver
            // poll, then service the response before resuming the driver.
            let first = poll_fn(|cx| {
                assert!(Pin::new(&mut responses).poll_next(cx).is_pending());
                assert!(driver.as_mut().poll(cx).is_pending());
                let Poll::Ready(first) = Pin::new(&mut responses).poll_next(cx) else {
                    panic!("response slot was not filled");
                };
                Poll::Ready(first)
            })
            .await
            .unwrap()
            .unwrap();
            assert_eq!(first.request_id, 2);
            assert!(
                matches!(first.body, Some(Body::CancelAck(ack)) if ack.status() == CancelStatus::NotActive)
            );
            let consume = async move {
                for id in 3..=last_id {
                    let reply = responses.next().await.unwrap().unwrap();
                    assert_eq!(reply.request_id, id);
                    assert!(
                        matches!(reply.body, Some(Body::CancelAck(ack)) if ack.status() == CancelStatus::NotActive)
                    );
                }
            };
            tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(driver, consume)
            })
            .await
            .unwrap();
        }
        assert!(!router.owner.lock().unwrap().peers.contains_key("shared"));
    }
}
