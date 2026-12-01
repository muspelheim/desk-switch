//! Reads and writes bounded workspace packets over an authenticated Noise stream.

use super::protocol::Packet;
use anyhow::{Result, ensure};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

// Leave room for the Noise tag inside the 16-bit encrypted block length.
const CHUNK: usize = 60 * 1024;
pub(super) const MAX_PACKET: usize = 16 * 1024 * 1024;
pub(super) const AUTH: Duration = Duration::from_secs(5);

pub(super) async fn write_packet(
    writer: &mut (impl tokio::io::AsyncWrite + Unpin),
    noise: &Arc<Mutex<snow::TransportState>>,
    packet: &Packet,
) -> Result<()> {
    let bytes = serde_json::to_vec(packet)?;
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_PACKET,
        "Workspace message is too large"
    );
    writer.write_u32(bytes.len() as u32).await?;
    for plain in bytes.chunks(CHUNK) {
        let mut encrypted = vec![0; plain.len() + 16];
        let count = noise.lock().unwrap().write_message(plain, &mut encrypted)?;
        writer.write_u16(count as u16).await?;
        writer.write_all(&encrypted[..count]).await?;
    }
    Ok(())
}
pub(super) async fn read_packet(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    noise: &Arc<Mutex<snow::TransportState>>,
) -> Result<Packet> {
    let size = reader.read_u32().await? as usize;
    ensure!(
        (1..=MAX_PACKET).contains(&size),
        "Invalid workspace message length"
    );
    let mut bytes = Vec::with_capacity(size.min(CHUNK));
    while bytes.len() < size {
        let count = reader.read_u16().await? as usize;
        ensure!(
            (17..=CHUNK + 16).contains(&count),
            "Invalid encrypted workspace block"
        );
        let mut encrypted = vec![0; count];
        reader.read_exact(&mut encrypted).await?;
        let mut plain = vec![0; count];
        let count = noise.lock().unwrap().read_message(&encrypted, &mut plain)?;
        ensure!(bytes.len() + count <= size, "Workspace block overflow");
        bytes.extend_from_slice(&plain[..count]);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

/// Writes one packet with a bounded wait, so a stalled peer cannot keep the
/// session open forever. The limit is a parameter because a keep-alive ping
/// uses a shorter budget than a real packet.
pub(super) async fn write_timed(
    writer: &mut (impl tokio::io::AsyncWrite + Unpin),
    noise: &Arc<Mutex<snow::TransportState>>,
    packet: &Packet,
    limit: Duration,
) -> Result<()> {
    match timeout(limit, write_packet(writer, noise, packet)).await {
        Ok(result) => result,
        Err(error) => Err(anyhow::Error::from(error)),
    }
}
