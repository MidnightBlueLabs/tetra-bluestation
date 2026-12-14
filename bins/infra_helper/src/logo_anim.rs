use std::io::{self, IsTerminal, Write};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const LOGO: &str = include_str!("../../../contrib/logo/logo_70.txt");
const SUBLOGO: &str = include_str!("../../../contrib/logo/logo_sub_70.txt");
const RESTORE: &str = "\x1b[0m\x1b[?7h\x1b[?25h\r\n";
const FPS: u32 = 20;

// Serialize drawing with signal cleanup, which exits while holding this lock.
static ACTIVE: Mutex<bool> = Mutex::new(false);

pub fn exit_after_restore() -> ! {
    let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if *active && let Err(error) = io::stdout().write_all(RESTORE.as_bytes()).and_then(|()| io::stdout().flush()) {
        eprintln!("[!] Could not restore terminal: {error}");
    }
    std::process::exit(130);
}

#[cfg(unix)]
fn terminal_size() -> Option<(usize, usize)> {
    use std::os::fd::AsRawFd;

    let mut size = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // stdout is a terminal and winsize is a valid, writable ioctl argument.
    let result = unsafe { libc::ioctl(io::stdout().as_raw_fd(), libc::TIOCGWINSZ, &mut size) };
    (result == 0 && size.ws_col > 0 && size.ws_row > 0).then_some((usize::from(size.ws_col), usize::from(size.ws_row)))
}

#[cfg(not(unix))]
fn terminal_size() -> Option<(usize, usize)> {
    None
}

fn write_active(text: &str) -> io::Result<()> {
    let _active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let mut stdout = io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

struct TerminalGuard;

impl TerminalGuard {
    fn start() -> io::Result<Self> {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        *active = true;
        let guard = Self;
        let result = io::stdout().write_all(b"\x1b[?25l\x1b[?7l").and_then(|()| io::stdout().flush());
        drop(active);
        result?;
        Ok(guard)
    }

    fn finish(self) -> io::Result<()> {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        let result = io::stdout().write_all(RESTORE.as_bytes()).and_then(|()| io::stdout().flush());
        *active = false;
        drop(active);
        std::mem::forget(self);
        result
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if *active {
            if let Err(error) = io::stdout().write_all(RESTORE.as_bytes()).and_then(|()| io::stdout().flush()) {
                eprintln!("[!] Could not restore terminal: {error}");
            }
            *active = false;
        }
    }
}

type Dots = Vec<Vec<u8>>;

fn unpack() -> Dots {
    const BITS: [[u32; 2]; 4] = [[1, 8], [2, 16], [4, 32], [64, 128]];
    let mut dots = Vec::new();
    for line in LOGO.lines() {
        for pair in BITS {
            let mut row = Vec::new();
            for ch in line.chars() {
                let cell = if ch == ' ' { 0 } else { ch as u32 - 0x2800 };
                row.extend(pair.map(|bit| u8::from(cell & bit != 0)));
            }
            dots.push(row);
        }
    }
    dots
}

fn resample(src: &Dots, width: usize, height: usize) -> Dots {
    let spans = |old: usize, new: usize| -> Vec<(usize, usize)> {
        if new > old {
            (0..new).map(|i| (i * old / new, i * old / new + 1)).collect()
        } else {
            (0..new)
                .map(|i| {
                    (
                        (i as f64 * old as f64 / new as f64).round_ties_even() as usize,
                        ((i + 1) as f64 * old as f64 / new as f64).round_ties_even() as usize,
                    )
                })
                .collect()
        }
    };
    let xs = spans(src[0].len(), width);
    let ys = spans(src.len(), height);
    ys.into_iter()
        .map(|(top, bottom)| {
            xs.iter()
                .map(|&(left, right)| {
                    let total: usize = src[top..bottom]
                        .iter()
                        .map(|row| row[left..right].iter().map(|&dot| usize::from(dot)).sum::<usize>())
                        .sum();
                    u8::from(total as f64 >= 0.38 * ((bottom - top) * (right - left)) as f64)
                })
                .collect()
        })
        .collect()
}

fn pack(dots: &Dots) -> Vec<String> {
    dots.as_chunks::<4>()
        .0
        .iter()
        .map(|rows| {
            (0..rows[0].len())
                .step_by(2)
                .map(|x| {
                    let n = rows[0][x]
                        | rows[1][x] << 1
                        | rows[2][x] << 2
                        | rows[3][x] << 6
                        | rows[0][x + 1] << 3
                        | rows[1][x + 1] << 4
                        | rows[2][x + 1] << 5
                        | rows[3][x + 1] << 7;
                    if n == 0 {
                        ' '
                    } else {
                        char::from_u32(0x2800 + u32::from(n)).unwrap()
                    }
                })
                .collect()
        })
        .collect()
}

fn turn(src: &Dots, angle: f64) -> Dots {
    let (mut sin, mut cos) = angle.sin_cos();
    let reflected;
    let src = if cos < 0.0 {
        reflected = src.iter().map(|row| row.iter().rev().copied().collect()).collect();
        cos = -cos;
        sin = -sin;
        &reflected
    } else {
        src
    };
    if sin.abs() < 1e-12 {
        return src.clone();
    }
    let width = src[0].len();
    let scale = 1.0 / (cos.abs() + 0.05 * sin.abs()).max(1.0);
    let offset = 0.05 * sin * scale;
    let center = (1.0 + offset) * width as f64 / 2.0;
    let lookup: Vec<_> = (0..width)
        .filter_map(|x| {
            if cos.abs() <= 1e-8 {
                return None;
            }
            let u = (x as f64 + 0.5 - center) / (cos * scale) + width as f64 / 2.0;
            (u >= 0.0 && u < width as f64).then_some((x, u as usize))
        })
        .collect();
    src.iter()
        .enumerate()
        .map(|(y, row)| {
            let mut out = vec![0; width];
            if let (Some(lo), Some(hi)) = (row.iter().position(|&x| x != 0), row.iter().rposition(|&x| x != 0)) {
                for &(x, u) in &lookup {
                    out[x] = row[u];
                }
                let outer = if sin >= 0.0 { lo } else { hi + 1 };
                let edge = width as f64 / 2.0 + (outer as f64 - width as f64 / 2.0) * cos * scale;
                let left = ((edge - offset.abs() * width as f64 / 2.0).round_ties_even() as isize).clamp(0, width as isize) as usize;
                let right = ((edge + offset.abs() * width as f64 / 2.0).round_ties_even() as isize).clamp(0, width as isize) as usize;
                for (x, dot) in out.iter_mut().enumerate().take(right).skip(left) {
                    *dot = u8::from(x == left || x == right - 1 || (x + y) % 2 == 0);
                }
            }
            out
        })
        .collect()
}

fn wait_until(deadline: Instant) {
    if let Some(delay) = deadline.checked_duration_since(Instant::now()) {
        std::thread::sleep(delay);
    }
}

fn fits(cols: usize, rows: usize, required_cols: usize, required_rows: usize) -> bool {
    cols > required_cols && rows >= required_rows
}

pub fn play() -> io::Result<()> {
    if !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || std::env::var("TERM").map_or(true, |term| term.is_empty() || term == "dumb")
    {
        return Ok(());
    }
    let Some((cols, rows)) = terminal_size() else {
        return Ok(());
    };
    let sub: Vec<&str> = SUBLOGO.lines().collect();
    let sub_width = sub.iter().map(|line| line.chars().count()).max().unwrap_or(0);
    if !fits(cols, rows, sub_width, sub.len() + 3) {
        return Ok(());
    }
    let original = unpack();
    let original_width = original[0].len() / 2;
    let original_height = original.len() / 4;
    let ratio = original_width as f64 / original_height as f64;
    let width = original_width
        .min(cols - 1)
        .min(((rows - sub.len() - 2) as f64 * ratio).round_ties_even() as usize);
    let height = ((width as f64 / ratio).round_ties_even() as usize).max(1).min(rows - sub.len() - 2);
    let dots = resample(&original, width * 2, height * 4);
    let still = pack(&dots);
    let required_rows = height + sub.len() + 2;
    let required_cols = width.max(sub_width);
    let enough_room = || terminal_size().is_some_and(|(c, r)| fits(c, r, required_cols, required_rows));
    let guard = TerminalGuard::start()?;
    let start = Instant::now();
    for (n, line) in still.iter().enumerate() {
        wait_until(start + Duration::from_secs_f64(n as f64 / height as f64));
        if !enough_room() {
            return guard.finish();
        }
        write_active(&format!("{}{line}", if n == 0 { "\r" } else { "\r\n" }))?;
    }
    wait_until(start + Duration::from_secs(1));
    let start = Instant::now();
    let rewind = format!("\r\x1b[{}A", height - 1);
    let mut tick = 1;
    let mut midpoint_shown = false;
    while tick < FPS * 3 {
        wait_until(start + Duration::from_secs_f64(tick as f64 / f64::from(FPS)));
        if !enough_room() {
            return guard.finish();
        }
        let mut t = (start.elapsed().as_secs_f64() / 3.0).min(1.0);
        if !midpoint_shown && t >= 0.5 {
            t = 0.5;
            midpoint_shown = true;
        }
        let angle = std::f64::consts::TAU * t * t * (3.0 - 2.0 * t);
        write_active(&format!("{rewind}{}", pack(&turn(&dots, angle)).join("\r\n")))?;
        tick = (tick + 1).max((start.elapsed().as_secs_f64() * f64::from(FPS)) as u32 + 1);
    }
    wait_until(start + Duration::from_secs(3));
    if !enough_room() {
        return guard.finish();
    }
    write_active(&format!("{rewind}{}\r\n", still.join("\r\n")))?;
    let text = sub.join("\n");
    let chars: Vec<char> = text.chars().collect();
    let start = Instant::now();
    for (index, ch) in chars.iter().enumerate() {
        wait_until(start + Duration::from_secs_f64(index as f64 / (chars.len() - 1).max(1) as f64));
        if !enough_room() {
            return guard.finish();
        }
        let mut bytes = [0; 4];
        write_active(if *ch == '\n' { "\r\n" } else { ch.encode_utf8(&mut bytes) })?;
    }
    wait_until(start + Duration::from_secs(1));
    guard.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resized_art_rotates_and_returns_to_original() {
        let original = unpack();
        let resized = resample(&original, 70, 64);
        assert_eq!(pack(&resized).len(), 16);
        assert!(pack(&resized).iter().all(|line| line.chars().count() == 35));
        assert_eq!(turn(&resized, 0.0), resized);
        assert_eq!(turn(&resized, std::f64::consts::TAU), resized);
        let reflected: Dots = resized.iter().map(|row| row.iter().rev().copied().collect()).collect();
        assert_eq!(turn(&resized, std::f64::consts::PI), reflected);
        assert_ne!(turn(&resized, std::f64::consts::FRAC_PI_2), resized);
    }
}
