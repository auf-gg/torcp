//! `Relay` of `ExitProxy.pas`: pumps bytes between the local client and the tunnel in both
//! directions, preserving half-close (EOF on one side shuts down writing on the other and the
//! opposite direction keeps flowing until it ends too).
//!
//! Unlike the Delphi version (which waited forever) every step is bounded: the relay ends when
//! no byte moved in either direction for the idle timeout, and each individual write must
//! finish within the idle timeout as well.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf, split};

/// `BUFFER_SIZE`.
const BUFFER_SIZE: usize = 32_768;
/// Idle limit of an established relay (no data either way).
pub(super) const RELAY_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Upper bound of the final best-effort `shutdown` of both writers.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

/// Handles one read result: forwards data (bounded by `idle`) or propagates EOF as a half
/// close. Returns `false` when the relay must end (read/write error or timeout).
async fn forward<W: AsyncWrite + Unpin>(
    read: std::io::Result<usize>,
    buf: &[u8],
    dest: &mut WriteHalf<W>,
    idle: Duration,
    source_open: &mut bool,
) -> bool {
    match read {
        Ok(0) => {
            *source_open = false;
            tokio::time::timeout(idle, dest.shutdown()).await.is_ok()
        }
        Ok(n) => matches!(
            tokio::time::timeout(idle, dest.write_all(&buf[..n])).await,
            Ok(Ok(()))
        ),
        Err(_) => false,
    }
}

/// Relays between `a` and `b` until both directions finished, an error occurred or nothing
/// happened for `idle`. Both streams are closed when it returns.
pub(super) async fn relay<A, B>(a: A, b: B, idle: Duration)
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    let (mut a_read, mut a_write): (ReadHalf<A>, WriteHalf<A>) = split(a);
    let (mut b_read, mut b_write): (ReadHalf<B>, WriteHalf<B>) = split(b);
    let mut a_buf = vec![0u8; BUFFER_SIZE];
    let mut b_buf = vec![0u8; BUFFER_SIZE];
    let (mut a_open, mut b_open) = (true, true);

    while a_open || b_open {
        let keep_going = tokio::select! {
            r = a_read.read(&mut a_buf), if a_open => {
                forward(r, &a_buf, &mut b_write, idle, &mut a_open).await
            }
            r = b_read.read(&mut b_buf), if b_open => {
                forward(r, &b_buf, &mut a_write, idle, &mut b_open).await
            }
            () = tokio::time::sleep(idle) => false,
        };
        if !keep_going {
            break;
        }
    }
    let grace = idle.min(SHUTDOWN_GRACE);
    let _ = tokio::time::timeout(grace, a_write.shutdown()).await;
    let _ = tokio::time::timeout(grace, b_write.shutdown()).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    const T: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn idle_relay_ends_and_closes_both_sides() {
        let (mut client, a) = duplex(1024);
        let (b, mut upstream) = duplex(1024);
        let task = tokio::spawn(relay(a, b, Duration::from_millis(100)));
        client.write_all(b"x").await.unwrap();
        let mut buf = [0u8; 1];
        upstream.read_exact(&mut buf).await.unwrap();
        // Silence: the relay must end by itself and close both ends.
        tokio::time::timeout(T, task).await.unwrap().unwrap();
        assert_eq!(client.read(&mut buf).await.unwrap(), 0);
        assert_eq!(upstream.read(&mut buf).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn activity_resets_idle_timer() {
        let (mut client, a) = duplex(1024);
        let (b, mut upstream) = duplex(1024);
        let task = tokio::spawn(relay(a, b, Duration::from_millis(300)));
        for _ in 0..4 {
            tokio::time::sleep(Duration::from_millis(150)).await;
            client.write_all(b"k").await.unwrap();
            let mut buf = [0u8; 1];
            upstream.read_exact(&mut buf).await.unwrap();
        }
        assert!(
            !task.is_finished(),
            "kept alive by traffic longer than the idle limit"
        );
        task.abort();
    }

    #[tokio::test]
    async fn half_close_keeps_other_direction_flowing() {
        let (mut client, a) = duplex(1024);
        let (b, mut upstream) = duplex(1024);
        let task = tokio::spawn(relay(a, b, T));
        client.write_all(b"req").await.unwrap();
        client.shutdown().await.unwrap(); // client done sending
        let mut got = Vec::new();
        upstream.read_to_end(&mut got).await.unwrap(); // EOF propagated
        assert_eq!(got, b"req");
        upstream.write_all(b"response").await.unwrap(); // still flows back
        upstream.shutdown().await.unwrap();
        let mut resp = Vec::new();
        client.read_to_end(&mut resp).await.unwrap();
        assert_eq!(resp, b"response");
        tokio::time::timeout(T, task).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn stalled_writer_is_bounded_by_idle() {
        // Tiny pipe and a peer that never reads: the write must time out, not hang.
        let (mut client, a) = duplex(1024);
        let (b, _upstream) = duplex(8);
        let task = tokio::spawn(relay(a, b, Duration::from_millis(150)));
        client.write_all(&[7u8; 512]).await.unwrap();
        tokio::time::timeout(T, task).await.unwrap().unwrap();
    }
}
