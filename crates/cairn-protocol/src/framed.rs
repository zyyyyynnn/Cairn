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

    pub fn has_buffered_read_bytes(&self) -> bool {
        !self.read_buf.is_empty()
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

impl<S: AsyncRead + AsyncWrite + Unpin> FramedPipeStream<S> {
    pub async fn read_more(&mut self, temp_buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(temp_buf).await?;
        self.read_buf.extend_from_slice(&temp_buf[..n]);
        Ok(n)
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
        let write_result = async {
            self.inner.write_all(&self.write_buf).await?;
            self.inner.flush().await
        }
        .await;
        self.discard_write_buf();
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
