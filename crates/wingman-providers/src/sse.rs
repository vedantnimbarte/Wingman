//! Guard in front of the `eventsource-stream` parser.

use bytes::{Bytes, BytesMut};
use futures::stream::{BoxStream, Stream, StreamExt};

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Drop a leading UTF-8 byte order mark from a response body.
///
/// The SSE format allows one, but `eventsource-stream` 0.2.3 panics on it
/// (RUSTSEC-2026-0733, no fixed release), so every provider runs its body
/// through here before `.eventsource()`. The mark may be split over chunks;
/// nothing is held back once the bytes seen so far cannot be the start of one.
pub(crate) fn strip_bom<S, E>(mut body: S) -> BoxStream<'static, Result<Bytes, E>>
where
    S: Stream<Item = Result<Bytes, E>> + Send + Unpin + 'static,
    E: Send + 'static,
{
    async_stream::stream! {
        let mut head = BytesMut::new();
        let mut error = None;
        while head.len() < BOM.len() && BOM.starts_with(&head) {
            match body.next().await {
                Some(Ok(chunk)) => head.extend_from_slice(&chunk),
                Some(Err(e)) => {
                    error = Some(e);
                    break;
                }
                None => break,
            }
        }
        let mut head = head.freeze();
        if head.starts_with(BOM) {
            head = head.slice(BOM.len()..);
        }
        if !head.is_empty() {
            yield Ok(head);
        }
        if let Some(e) = error {
            yield Err(e);
        }
        while let Some(chunk) = body.next().await {
            yield chunk;
        }
    }
    .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventsource_stream::Eventsource;

    async fn data(chunks: &[&'static [u8]]) -> Vec<String> {
        let chunks: Vec<Result<Bytes, std::io::Error>> =
            chunks.iter().map(|c| Ok(Bytes::from_static(c))).collect();
        strip_bom(futures::stream::iter(chunks))
            .eventsource()
            .map(|e| e.expect("event").data)
            .collect()
            .await
    }

    #[tokio::test]
    async fn leading_bom_is_dropped_whole_or_split() {
        assert_eq!(data(&[b"\xEF\xBB\xBFdata: a\n\n"]).await, ["a"]);
        assert_eq!(
            data(&[b"\xEF", b"\xBB", b"\xBFdata: a\n\n", b"data: b\n\n"]).await,
            ["a", "b"]
        );
    }

    #[tokio::test]
    async fn streams_without_a_bom_are_untouched() {
        assert_eq!(
            data(&[b"da", b"ta: a\n\n", b"data: b\n\n"]).await,
            ["a", "b"]
        );
        assert!(data(&[]).await.is_empty());
    }

    #[tokio::test]
    async fn an_early_error_still_comes_through() {
        let body = futures::stream::iter(vec![
            Ok(Bytes::from_static(b"\xEF")),
            Err(std::io::Error::other("cut")),
        ]);
        let out: Vec<_> = strip_bom(body).collect().await;
        assert_eq!(out.len(), 2);
        assert!(out[1].is_err());
    }
}
