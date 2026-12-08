// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Length-prefixed frame transport over any async byte stream.
//!
//! Buffers shrink back to their baselines after use so long-lived pipes do not retain the
//! largest frame they ever carried.

use crate::codec::{
    CodecError, FrameHeader, encode_frame_into, peek_frame_header, try_decode_frame,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::future::Future;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const BASE_IO_TIMEOUT: Duration = Duration::from_secs(10);
pub const READ_BUF_BASELINE: usize = 65_536;
pub const WRITE_BUF_BASELINE: usize = 4_096;

pub struct FramedPipeStream<S> {
    inner: S,
    read_buf: Vec<u8>,
    write_buf: Vec<u8>,
}

impl<S> FramedPipeStream<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            read_buf: Vec::with_capacity(READ_BUF_BASELINE),
            write_buf: Vec::with_capacity(WRITE_BUF_BASELINE),
        }
    }

    pub fn inner(&mut self) -> &mut S {
        &mut self.inner
    }

    pub fn into_inner(self) -> S {
        self.inner
    }

    pub fn peek_header(&self) -> Result<Option<FrameHeader>, CodecError> {
        peek_frame_header(&self.read_buf)
    }

    pub fn try_decode<T: DeserializeOwned>(&mut self) -> Result<Option<T>, CodecError> {
        match try_decode_frame(&self.read_buf)? {
            Some((consumed, value)) => {
                if consumed == self.read_buf.len() {
                    self.read_buf.clear();
                } else {
                    self.read_buf.drain(0..consumed);
                }
                self.shrink_read_buf_to_baseline();
                Ok(Some(value))
            }
            None => Ok(None),
        }
    }

    pub fn reset_read_buf(&mut self) {
        self.read_buf.clear();
        if self.read_buf.capacity() > READ_BUF_BASELINE {
            self.read_buf.shrink_to(READ_BUF_BASELINE);
        }
    }

    fn shrink_read_buf_to_baseline(&mut self) {
        if self.read_buf.capacity() > READ_BUF_BASELINE && self.read_buf.len() <= READ_BUF_BASELINE
        {
            self.read_buf.shrink_to(READ_BUF_BASELINE);
        }
    }

    fn shrink_write_buf_to_baseline(&mut self) {
        if self.write_buf.capacity() > WRITE_BUF_BASELINE {
            self.write_buf.shrink_to(WRITE_BUF_BASELINE);
        }
    }
}

fn ensure_non_empty_temp_buf(temp_buf: &[u8]) -> std::io::Result<()> {
    if temp_buf.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "framed pipe read requires a non-empty temporary buffer",
        ));
    }
    Ok(())
}

impl<S: AsyncRead + AsyncWrite + Unpin> FramedPipeStream<S> {
    pub async fn read_more(&mut self, temp_buf: &mut [u8]) -> std::io::Result<usize> {
        ensure_non_empty_temp_buf(temp_buf)?;
        let n = self.inner.read(temp_buf).await?;
        self.read_buf.extend_from_slice(&temp_buf[..n]);
        Ok(n)
    }

    /// Waits for `ready` while continuously monitoring the underlying stream for peer disconnect.
    ///
    /// Returns `Ok(true)` if the peer closed the connection before `ready` completed, or `Ok(false)`
    /// once `ready` fires. Any pipelined request bytes arriving during the wait remain queued in
    /// the frame read buffer up to `max_buffered_bytes`.
    pub async fn wait_until_or_disconnect<F, C>(
        &mut self,
        temp_buf: &mut [u8],
        max_buffered_bytes: usize,
        ready: F,
        is_closed_err: C,
    ) -> std::io::Result<bool>
    where
        F: Future<Output = ()>,
        C: Fn(&std::io::Error) -> bool,
    {
        ensure_non_empty_temp_buf(temp_buf)?;
        let mut ready = std::pin::pin!(ready);
        loop {
            let room = max_buffered_bytes.saturating_sub(self.read_buf.len());
            if room == 0 {
                let ready_now = std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(ready.as_mut().poll(cx).is_ready())
                })
                .await;
                if ready_now {
                    return Ok(false);
                }
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "framed pipe read buffer is full; disconnect monitoring cannot continue",
                ));
            }
            let read_len = room.min(temp_buf.len());
            enum Step {
                Ready,
                Read(std::io::Result<usize>),
            }
            let step = {
                let mut read_fut = std::pin::pin!(self.inner.read(&mut temp_buf[..read_len]));
                std::future::poll_fn(|cx| {
                    if ready.as_mut().poll(cx).is_ready() {
                        return std::task::Poll::Ready(Step::Ready);
                    }
                    match read_fut.as_mut().poll(cx) {
                        std::task::Poll::Ready(res) => std::task::Poll::Ready(Step::Read(res)),
                        std::task::Poll::Pending => std::task::Poll::Pending,
                    }
                })
                .await
            };
            match step {
                Step::Ready => return Ok(false),
                Step::Read(Ok(0)) => return Ok(true),
                Step::Read(Ok(n)) => self.read_buf.extend_from_slice(&temp_buf[..n]),
                Step::Read(Err(err)) if is_closed_err(&err) => return Ok(true),
                Step::Read(Err(err)) => return Err(err),
            }
        }
    }

    /// Reads one chunk under a caller-chosen timeout tier: the long idle tier before a frame
    /// starts, or the short tier while a partial frame is in flight. A closed peer reads as a
    /// zero-length read, and an elapsed tier fails with `TimedOut`.
    pub async fn read_timeout_or_disconnect<C>(
        &mut self,
        temp_buf: &mut [u8],
        timeout: Duration,
        has_partial_frame: bool,
        is_closed_err: C,
    ) -> std::io::Result<usize>
    where
        C: Fn(&std::io::Error) -> bool,
    {
        match tokio::time::timeout(timeout, self.read_more(temp_buf)).await {
            Ok(Ok(n)) => Ok(n),
            Ok(Err(err)) if is_closed_err(&err) => Ok(0),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                if has_partial_frame {
                    "timed out waiting for complete request frame"
                } else {
                    "timed out waiting for request frame"
                },
            )),
        }
    }

    pub fn stage_frame<T: Serialize>(
        &mut self,
        version: u16,
        payload: &T,
    ) -> Result<(), CodecError> {
        self.write_buf.clear();
        encode_frame_into(&mut self.write_buf, version, payload)
    }

    pub fn discard_staged_frame(&mut self) {
        self.discard_write_buf();
    }

    pub async fn write_staged_frame(&mut self) -> std::io::Result<()> {
        struct WriteBufGuard<'a> {
            target: &'a mut Vec<u8>,
            buf: Vec<u8>,
        }
        impl Drop for WriteBufGuard<'_> {
            fn drop(&mut self) {
                *self.target = std::mem::take(&mut self.buf);
                self.target.clear();
                if self.target.capacity() > WRITE_BUF_BASELINE {
                    self.target.shrink_to(WRITE_BUF_BASELINE);
                }
            }
        }
        let buf = std::mem::take(&mut self.write_buf);
        let guard = WriteBufGuard {
            target: &mut self.write_buf,
            buf,
        };
        let write_result = async {
            self.inner.write_all(&guard.buf).await?;
            self.inner.flush().await
        }
        .await;
        drop(guard);
        write_result
    }

    pub async fn write_frame<T: Serialize>(
        &mut self,
        version: u16,
        payload: &T,
    ) -> std::io::Result<()> {
        if let Err(error) = self.stage_frame(version, payload) {
            self.discard_write_buf();
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error));
        }
        self.write_staged_frame().await
    }

    fn discard_write_buf(&mut self) {
        self.write_buf.clear();
        self.shrink_write_buf_to_baseline();
    }

    pub async fn write_all_flush(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.inner.write_all(bytes).await?;
        self.inner.flush().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::FramedPipeStream;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    struct DummyStream;

    impl AsyncRead for DummyStream {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for DummyStream {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn read_more_rejects_empty_temp_buffer() {
        let mut stream = FramedPipeStream::new(DummyStream);
        let mut empty = [];
        let mut fut = std::pin::pin!(stream.read_more(&mut empty));
        let mut cx = Context::from_waker(Waker::noop());
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(Err(err)) => assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput),
            other => panic!("expected InvalidInput for empty temp_buf, got {other:?}"),
        }
    }
}
