//! Dependency-free microbenchmarks. Run with `cargo bench -p tetra-core --bench bitbuffer`.

use std::hint::black_box;
use std::time::{Duration, Instant};

use tetra_core::BitBuffer;

const FIELD_WIDTHS: &[usize] = &[1, 2, 3, 5, 6, 8, 14, 16, 24, 32, 64];
const FIELD_REPEATS: usize = 16;

struct Runner {
    filter: String,
    list: bool,
    samples: usize,
    sample_time: Duration,
    matched: usize,
}

impl Runner {
    fn from_args() -> Self {
        let mut runner = Self {
            filter: String::new(),
            list: false,
            samples: 11,
            sample_time: Duration::from_millis(10),
            matched: 0,
        };
        for arg in std::env::args().skip(1) {
            match arg.as_str() {
                "--bench" => {} // Cargo supplies this for harness=false benchmarks.
                "--quick" => {
                    runner.samples = 3;
                    runner.sample_time = Duration::from_millis(2);
                }
                "--list" => runner.list = true,
                "--help" | "-h" => {
                    println!("Usage: cargo bench -p tetra-core --bench bitbuffer -- [FILTER] [--quick] [--list]");
                    std::process::exit(0);
                }
                _ if !arg.starts_with('-') && runner.filter.is_empty() => runner.filter = arg,
                _ => {
                    eprintln!("Unknown argument: {arg}; use --help for usage");
                    std::process::exit(2);
                }
            }
        }
        runner
    }

    fn bench(&mut self, name: &str, bits_per_iteration: usize, mut operation: impl FnMut()) {
        if !name.contains(&self.filter) {
            return;
        }
        self.matched += 1;
        if self.list {
            println!("{name}");
            return;
        }

        // Calibrate batch size and warm up the operation before collecting samples.
        // Timing batches avoids an Instant::now() call for each tiny buffer operation.
        let mut iterations = 1u64;
        loop {
            if time_batch(iterations, &mut operation) >= self.sample_time {
                break;
            }
            iterations = iterations.checked_mul(2).expect("benchmark iteration count overflow");
        }

        let mut ns_per_iteration: Vec<f64> = (0..self.samples)
            .map(|_| time_batch(iterations, &mut operation).as_secs_f64() * 1e9 / iterations as f64)
            .collect();
        ns_per_iteration.sort_by(f64::total_cmp);
        let median = ns_per_iteration[self.samples / 2];
        let mibit_per_sec = bits_per_iteration as f64 / (median * 1e-9) / (1024.0 * 1024.0);
        println!(
            "{name:<46} {median:>12.1} {min:>12.1} {max:>12.1} {mibit_per_sec:>12.2}",
            min = ns_per_iteration[0],
            max = ns_per_iteration[self.samples - 1],
        );
    }
}

fn time_batch(iterations: u64, operation: &mut impl FnMut()) -> Duration {
    let start = Instant::now();
    for _ in 0..iterations {
        operation();
    }
    start.elapsed()
}

fn bytes(bits: usize) -> Vec<u8> {
    (0..bits.div_ceil(8))
        .map(|i| (i as u8).wrapping_mul(73).wrapping_add(0xa5))
        .collect()
}

fn field_value(width: usize) -> u64 {
    0xa5c3_96f0_5a3c_690f >> (64 - width)
}

fn fields(runner: &mut Runner) {
    let bits = FIELD_WIDTHS.iter().sum::<usize>() * FIELD_REPEATS;
    for offset in [0, 3] {
        let mut read = BitBuffer::from_bytes(&bytes(bits + offset));
        runner.bench(&format!("fields/read_mixed/offset_{offset}"), bits, || {
            let read = black_box(&mut read);
            read.seek(offset);
            for _ in 0..FIELD_REPEATS {
                for &width in FIELD_WIDTHS {
                    black_box(read.read_bits(width).unwrap());
                }
            }
        });

        let mut write = BitBuffer::new(bits + offset);
        runner.bench(&format!("fields/write_mixed/offset_{offset}"), bits, || {
            write.seek(offset);
            for _ in 0..FIELD_REPEATS {
                for &width in FIELD_WIDTHS {
                    write.write_bits(black_box(field_value(width)), width);
                }
            }
            black_box(&write);
        });

        // Exercise the full-width path separately, including a 64-bit field spanning 9 bytes.
        let bits = 64 * FIELD_REPEATS;
        let mut read = BitBuffer::from_bytes(&bytes(bits + offset));
        runner.bench(&format!("fields/read_u64/offset_{offset}"), bits, || {
            let read = black_box(&mut read);
            read.seek(offset);
            for _ in 0..FIELD_REPEATS {
                black_box(read.read_bits(64).unwrap());
            }
        });
        let mut write = BitBuffer::new(bits + offset);
        runner.bench(&format!("fields/write_u64/offset_{offset}"), bits, || {
            write.seek(offset);
            for _ in 0..FIELD_REPEATS {
                write.write_bits(black_box(field_value(64)), 64);
            }
            black_box(&write);
        });
    }
}

fn bulk(runner: &mut Runner) {
    // A normal-burst payload and a larger PDU-sized buffer. The latter has a partial final byte.
    for bits in [432usize, 4093] {
        let packed = bytes(bits);
        for offset in [0, 3] {
            let suffix = format!("{bits}_bits/offset_{offset}");
            let mut source = BitBuffer::from_bytes(&bytes(bits + offset));
            let mut output = vec![0u8; bits.div_ceil(8)];
            runner.bench(&format!("bulk/read_slice/{suffix}"), bits, || {
                let source = black_box(&mut source);
                source.seek(offset);
                source.read_bits_into_slice(black_box(&mut output), bits).unwrap();
                black_box(&output);
            });

            let mut destination = BitBuffer::new(bits + offset);
            runner.bench(&format!("bulk/write_slice/{suffix}"), bits, || {
                destination.seek(offset);
                destination.write_from_slice(black_box(&packed), bits);
                black_box(&destination);
            });

            // Different source/destination offsets exercise realignment during PDU assembly.
            runner.bench(&format!("bulk/copy_bits/{suffix}"), bits, || {
                source.seek(0);
                destination.seek(offset);
                destination.copy_bits(black_box(&mut source), bits);
                black_box(&destination);
            });

            runner.bench(&format!("bulk/xor/{suffix}"), bits, || {
                destination.seek(offset);
                destination.xor_bytearr(black_box(&packed), bits).unwrap();
                black_box(&destination);
            });

            runner.bench(&format!("bulk/write_zeroes/{suffix}"), bits, || {
                destination.seek(offset);
                destination.write_zeroes(black_box(bits));
                black_box(&destination);
            });
            runner.bench(&format!("bulk/write_ones/{suffix}"), bits, || {
                destination.seek(offset);
                destination.write_ones(black_box(bits));
                black_box(&destination);
            });
        }
    }
}

fn conversions_and_growth(runner: &mut Runner) {
    for bits in [432usize, 4093] {
        let packed = bytes(bits);
        let unpacked: Vec<u8> = (0..bits).map(|i| (packed[i / 8] >> (7 - i % 8)) & 1).collect();
        runner.bench(&format!("convert/from_bitarr/{bits}_bits"), bits, || {
            black_box(BitBuffer::from_bitarr(black_box(&unpacked)));
        });

        let mut source = BitBuffer::from_bytes(&packed);
        let mut output = vec![0u8; bits];
        runner.bench(&format!("convert/to_bitarr/{bits}_bits"), bits, || {
            let source = black_box(&mut source);
            source.seek(0);
            source.to_bitarr(black_box(&mut output));
            black_box(&output);
        });

        let mut source = BitBuffer::from_bytes(&bytes(bits + 3));
        runner.bench(&format!("convert/to_bitarr_unaligned/{bits}_bits"), bits, || {
            let source = black_box(&mut source);
            source.seek(3);
            source.to_bitarr(black_box(&mut output));
            black_box(&output);
        });
        for offset in [0, 3] {
            let mut destination = BitBuffer::new(bits + offset);
            runner.bench(&format!("convert/copy_bitarr/{bits}_bits/offset_{offset}"), bits, || {
                destination.seek(offset);
                destination.copy_bits_from_bitarr(black_box(&unpacked));
                black_box(&destination);
            });
        }

        // Allocate afresh each iteration so the growth case actually reallocates every time.
        for initial_capacity in [0, bits] {
            let kind = if initial_capacity == 0 { "grow_from_empty" } else { "preallocated" };
            runner.bench(&format!("allocate/{kind}/{bits}_bits"), bits, || {
                let mut buffer = BitBuffer::new_autoexpand(black_box(initial_capacity));
                buffer.write_from_slice(black_box(&packed), bits);
                black_box(buffer);
            });
        }
    }
}

fn main() {
    let mut runner = Runner::from_args();
    if !runner.list {
        println!(
            "BitBuffer: {} samples per case; times cover one complete batch/payload",
            runner.samples
        );
        println!(
            "{:<46} {:>12} {:>12} {:>12} {:>12}",
            "case", "median ns", "min ns", "max ns", "Mibit/s"
        );
    }
    fields(&mut runner);
    bulk(&mut runner);
    conversions_and_growth(&mut runner);
    if runner.matched == 0 {
        eprintln!("No benchmark matches {:?}", runner.filter);
        std::process::exit(2);
    }
}
