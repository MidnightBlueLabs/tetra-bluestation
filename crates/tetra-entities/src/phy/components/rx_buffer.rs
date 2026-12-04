//! Assemble contiguous FFT input blocks across short reads and SDR discontinuities.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tetra_pdus::phy::traits::rxtx_dev::RxTxDevError;

use super::dsp_types::*;
use super::fcfb::{BlockCount, InputBlockSize};
use super::soapyio::RxRead;

const NO_PROGRESS_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn check_running(running: Option<&AtomicBool>) -> Result<(), RxTxDevError> {
    if running.is_some_and(|flag| !flag.load(Ordering::Relaxed)) {
        Err(RxTxDevError::Cancelled)
    } else {
        Ok(())
    }
}

pub(super) struct RxBlockBuffer {
    pub samples: Vec<ComplexSample>,
    pub block_count: BlockCount,
    size: InputBlockSize,
    has_block: bool,
    last_warning: Option<Instant>,
    discontinuities_since_warning: usize,
}

impl RxBlockBuffer {
    pub fn new(size: InputBlockSize) -> Self {
        Self {
            samples: vec![ComplexSample::ZERO; size.new + size.overlap],
            block_count: 0,
            size,
            has_block: false,
            last_warning: None,
            discontinuities_since_warning: 0,
        }
    }

    fn warn_discontinuity(&mut self, reason: &str) {
        self.discontinuities_since_warning += 1;
        if self.last_warning.is_none_or(|last| last.elapsed() >= Duration::from_secs(1)) {
            tracing::warn!(
                "SDR RX {} ({} discontinuities since last report); discarding incomplete block and resynchronizing",
                reason,
                self.discontinuities_since_warning,
            );
            self.last_warning = Some(Instant::now());
            self.discontinuities_since_warning = 0;
        }
    }

    /// Returns true when timing/filter history must be reset before processing this block.
    pub fn receive(
        &mut self,
        read: impl FnMut(&mut [ComplexSample]) -> Result<RxRead, RxTxDevError>,
        running: Option<&AtomicBool>,
    ) -> Result<bool, RxTxDevError> {
        self.receive_with_timeout(read, running, NO_PROGRESS_TIMEOUT)
    }

    fn receive_with_timeout(
        &mut self,
        mut read: impl FnMut(&mut [ComplexSample]) -> Result<RxRead, RxTxDevError>,
        running: Option<&AtomicBool>,
        no_progress_timeout: Duration,
    ) -> Result<bool, RxTxDevError> {
        let mut filled = 0;
        let mut align = !self.has_block;
        if self.has_block {
            self.block_count += 1;
            self.samples.copy_within(self.size.new..self.size.new + self.size.overlap, 0);
            filled = self.size.overlap;
        }
        self.has_block = false;
        let mut discontinuity = false;
        let mut last_progress = Instant::now();

        loop {
            check_running(running)?;
            if last_progress.elapsed() >= no_progress_timeout {
                tracing::error!("SDR RX supplied no samples for {:?}", no_progress_timeout);
                return Err(RxTxDevError::RxNoProgress);
            }

            // Every read is bounded by actual buffer capacity, including during realignment.
            let status = read(&mut self.samples[filled..])?;
            check_running(running)?;
            match status {
                RxRead::Overflow => {
                    self.warn_discontinuity("overflow");
                    filled = 0;
                    align = true;
                    discontinuity = true;
                    // Some drivers return immediately on repeated errors. Avoid a busy loop.
                    std::thread::sleep(Duration::from_millis(1));
                }
                RxRead::Timeout => {
                    // Keep partial samples; a timeout does not establish a discontinuity.
                    std::thread::sleep(Duration::from_millis(1));
                }
                RxRead::Samples(result) => {
                    if result.len == 0 {
                        std::thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    if result.len > self.samples.len() - filled {
                        return Err(RxTxDevError::RxStreamError {
                            code: 0,
                            message: "SDR returned more samples than requested".to_string(),
                        });
                    }
                    last_progress = Instant::now();
                    let block_size = self.size.new as SampleCount;
                    let expected = self.block_count * block_size + filled as SampleCount;
                    if align || result.count != expected {
                        if !align {
                            self.warn_discontinuity("timestamp gap");
                            discontinuity = true;
                        }
                        // Start at the first complete block boundary in or after this read.
                        // Keep any samples beyond that boundary; otherwise the next bounded
                        // read continues searching. Re-evaluate timestamps on EVERY read so
                        // a second overflow/gap during realignment cannot corrupt a block.
                        self.block_count = -(-result.count).div_euclid(block_size);
                        let skip = (self.block_count * block_size - result.count) as usize;
                        let retained = result.len.saturating_sub(skip);
                        if retained > 0 {
                            self.samples.copy_within(filled + skip..filled + result.len, 0);
                        }
                        filled = retained;
                        align = retained == 0;
                    } else {
                        filled += result.len;
                    }

                    if filled == self.samples.len() {
                        self.has_block = true;
                        return Ok(discontinuity);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::soapyio::RxResult;
    use super::*;

    fn buffer() -> RxBlockBuffer {
        RxBlockBuffer::new(InputBlockSize { new: 12, overlap: 4 })
    }

    fn samples(dst: &mut [ComplexSample], count: &mut SampleCount, limit: usize) -> RxRead {
        let start = *count;
        let len = dst.len().min(limit);
        for sample in &mut dst[..len] {
            *sample = ComplexSample::new(*count as f32, 0.0);
            *count += 1;
        }
        RxRead::Samples(RxResult { count: start, len })
    }

    fn assert_contiguous(block: &RxBlockBuffer) {
        let start = block.block_count * block.size.new as SampleCount;
        for (i, sample) in block.samples.iter().enumerate() {
            assert_eq!(sample.re, (start + i as SampleCount) as f32);
        }
    }

    #[test]
    fn short_reads_and_timeouts_preserve_partial_blocks_and_overlap() {
        let mut block = buffer();
        let mut count = 0;
        let mut reads = 0;
        for expected_block in 0..3 {
            let reset = block
                .receive(
                    |dst| {
                        reads += 1;
                        Ok(if reads % 2 == 0 {
                            RxRead::Timeout
                        } else {
                            samples(dst, &mut count, 3)
                        })
                    },
                    None,
                )
                .unwrap();
            assert!(!reset);
            assert_eq!(block.block_count, expected_block);
            assert_contiguous(&block);
        }
    }

    #[test]
    fn overflow_discards_partial_block_even_without_a_timestamp_gap() {
        for after_overflow in [4, 35, 0] {
            let mut block = buffer();
            let mut count = 0;
            let mut reads = 0;
            let reset = block
                .receive(
                    |dst| {
                        reads += 1;
                        if reads == 2 {
                            count = after_overflow;
                            return Ok(RxRead::Overflow);
                        }
                        Ok(samples(dst, &mut count, 4))
                    },
                    None,
                )
                .unwrap();
            assert!(reset);
            assert_contiguous(&block);
            assert_eq!(block.block_count, -(-after_overflow).div_euclid(12));
        }
    }

    #[test]
    fn repeated_gaps_during_realignment_do_not_mix_samples() {
        let mut block = buffer();
        let mut count = 0;
        block.receive(|dst| Ok(samples(dst, &mut count, usize::MAX)), None).unwrap();
        let mut reads = 0;
        let reset = block
            .receive(
                |dst| {
                    reads += 1;
                    match reads {
                        1 => count = 17,
                        2 => count = 26,
                        3 => return Ok(RxRead::Overflow),
                        4 => count = 41,
                        _ => {}
                    }
                    Ok(samples(dst, &mut count, 2))
                },
                None,
            )
            .unwrap();
        assert!(reset);
        assert_eq!(block.block_count, 4);
        assert_contiguous(&block);
    }

    #[test]
    fn realignment_with_short_reads_stays_within_buffer_capacity() {
        let mut block = RxBlockBuffer::new(InputBlockSize {
            new: 24_576,
            overlap: 8_192,
        });
        let mut count = 0;
        block.receive(|dst| Ok(samples(dst, &mut count, usize::MAX)), None).unwrap();
        // Resume off a block boundary and rebuild from small, bounded reads.
        count = 25_000;
        let reset = block
            .receive(
                |dst| {
                    assert!(dst.len() <= 32_768);
                    Ok(samples(dst, &mut count, 576))
                },
                None,
            )
            .unwrap();
        assert!(reset);
        assert_contiguous(&block);
    }

    #[test]
    fn cancellation_interrupts_timeouts_overflows_and_discard_reads() {
        for kind in 0..3 {
            let mut block = buffer();
            let running = AtomicBool::new(true);
            let mut reads = 0;
            let error = block
                .receive(
                    |dst| {
                        reads += 1;
                        if reads == 5 {
                            running.store(false, Ordering::Relaxed);
                        }
                        Ok(match kind {
                            0 => RxRead::Timeout,
                            1 => RxRead::Overflow,
                            _ => samples(dst, &mut (reads * 12 + 1), 1),
                        })
                    },
                    Some(&running),
                )
                .unwrap_err();
            assert_eq!(error, RxTxDevError::Cancelled);
            assert_eq!(reads, 5);
        }
    }

    #[test]
    fn missing_samples_eventually_fail_instead_of_spinning_forever() {
        for kind in 0..3 {
            let mut block = buffer();
            let error = block
                .receive_with_timeout(
                    |_| {
                        Ok(match kind {
                            0 => RxRead::Timeout,
                            1 => RxRead::Overflow,
                            _ => RxRead::Samples(RxResult { count: 0, len: 0 }),
                        })
                    },
                    None,
                    Duration::from_millis(5),
                )
                .unwrap_err();
            assert_eq!(error, RxTxDevError::RxNoProgress);
        }
    }

    #[test]
    fn fatal_error_keeps_driver_details() {
        let mut block = buffer();
        let expected = RxTxDevError::RxStreamError {
            code: -2,
            message: "device disconnected".to_string(),
        };
        assert_eq!(block.receive(|_| Err(expected.clone()), None).unwrap_err(), expected);
    }
}
