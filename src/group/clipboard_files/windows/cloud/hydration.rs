//! Validate and fulfill bounded native file reads on background workers.
use crate::group::clipboard_files::windows::cloud::callbacks::Request;
use crate::group::clipboard_files::windows::cloud::paths::{attributes, identity};
use crate::group::clipboard_files::windows::cloud::worker::{Keepalive, Work};
use crate::group::clipboard_files::windows::cloud::{BLOCK, STATUS_OK};
use anyhow::{Context, Result, bail, ensure};
use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

pub(super) fn cancellable_lock<'a, T>(
    lock: &'a Mutex<T>,
    cancelled: &AtomicBool,
) -> Result<MutexGuard<'a, T>> {
    loop {
        ensure!(
            !cancelled.load(Ordering::Acquire),
            "The native file read was cancelled"
        );
        match lock.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::WouldBlock) => {
                thread::park_timeout(Duration::from_millis(50))
            }
            Err(_) => bail!("The native file operation stopped"),
        }
    }
}
#[cfg(test)]
pub(super) fn valid_range(offset: i64, length: i64, size: u64) -> bool {
    offset >= 0
        && length > 0
        && (offset as u64).is_multiple_of(4096)
        && (offset as u64)
            .checked_add(length as u64)
            .is_some_and(|end| end <= size && ((length as u64).is_multiple_of(4096) || end == size))
}
pub(super) fn requested_range(offset: i64, length: i64, size: u64) -> Option<(u64, u64)> {
    if offset < 0 || length == 0 || length < -1 || offset as u64 >= size {
        return None;
    }
    let offset = offset as u64;
    let end = if length == -1 {
        size
    } else {
        offset.checked_add(length as u64)?.min(size)
    };
    (offset.is_multiple_of(4096)
        && end > offset
        && ((end - offset).is_multiple_of(4096) || end == size))
        .then_some((offset, end - offset))
}
pub(super) fn cancelled_range_covers(offset: i64, length: i64, required: (u64, u64)) -> bool {
    if offset < 0 || length == 0 || length < -1 || offset as u64 > required.0 {
        return false;
    }
    let end = if length == -1 {
        u64::MAX
    } else {
        let Some(end) = (offset as u64).checked_add(length as u64) else {
            return false;
        };
        end
    };
    required
        .0
        .checked_add(required.1)
        .is_some_and(|required_end| end >= required_end)
}
pub(super) fn hydrate(work: &Work, request: &Request) -> Result<()> {
    let state = &work.root.state;
    let session = state.session(request, None)?;
    let _keepalive = Keepalive::start(work, request, None);
    // Serialize two range requests for the same file; consumers still have
    // independent cancellation and leases, with one shared network transfer.
    let _file_lock = cancellable_lock(&state.file_locks[request.index], &work.cancelled)?;
    work.check()?;
    let size = state.file_size(request.index)?;
    let (start, length) = request.range.context("Missing native data-demand range")?;
    let end = start
        .checked_add(length)
        .context("Native data-demand overflow")?;
    ensure!(end <= size, "The native data demand exceeded its file");
    let mut pinned = state.source(request.index, &session, &work.cancelled)?;
    let source = &mut pinned.as_mut().unwrap().file;
    let path = state.path(&work.root, request.index);
    let (_, before) = attributes(&path)?;
    let expected = *state
        .identities
        .lock()
        .unwrap()
        .get(&request.index)
        .context("The native file was removed")?;
    ensure!(
        before.file == expected.file && before.volume == expected.volume && before.size == size,
        "The native clipboard cache changed"
    );
    source.seek(SeekFrom::Start(start))?;
    let mut data = vec![0u8; BLOCK];
    let mut offset = start;
    while offset < end {
        work.check()?;
        session.wait_unpaused_cancellable(&work.cancelled)?;
        let count = (end - offset).min(BLOCK as u64) as usize;
        source.read_exact(&mut data[..count])?;
        state.transfer(request, offset, &data[..count])?;
        session.report_read(request.index, offset, count)?;
        offset += count as u64;
    }
    // Validation is deliberately separate from TransferData: an unverified
    // placeholder must not become a completed native Move by being renamed.
    source.seek(SeekFrom::Start(start))?;
    let mut received = vec![0u8; BLOCK];
    offset = start;
    while offset < end {
        work.check()?;
        let count = (end - offset).min(BLOCK as u64) as usize;
        source.read_exact(&mut data[..count])?;
        state.retrieve(request, offset, &mut received[..count])?;
        ensure!(
            received[..count] == data[..count],
            "The native clipboard cache failed verification"
        );
        offset += count as u64;
    }
    ensure!(
        identity(&pinned.as_ref().unwrap().file)? == pinned.as_ref().unwrap().identity,
        "The verified transfer cache changed while reading"
    );
    let (_, verified) = attributes(&path)?;
    ensure!(
        verified.volume == expected.volume
            && verified.file == expected.file
            && verified.size == size,
        "The native clipboard cache changed while hydrating"
    );
    work.check()?;
    // Capture the generation before releasing the caller's pending read. Later
    // writes must invalidate Move authorization rather than becoming our data.
    let complete = {
        let mut hydrated = state.hydrated.lock().unwrap();
        let coverage = hydrated.entry(request.index).or_default();
        coverage.add(start, length, size)?;
        coverage.covers(size)
    };
    if complete {
        state
            .verified
            .lock()
            .unwrap()
            .insert(request.index, verified);
    }
    // Count only the filter's required demand from the external consumer.
    // Explicit pre-rename hydration and optional/speculative bytes never prove
    // that the native copy consumer requested a complete file.
    if !request.self_process
        && let Some(consumer) = &request.consumer
    {
        state
            .consumer_reads
            .lock()
            .unwrap()
            .entry((consumer.process_id, consumer.started, request.index))
            .or_default()
            .add(start, length, size)?;
    }
    state.ack_data(request, start, length, STATUS_OK)?;
    Ok(())
}
