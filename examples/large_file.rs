//! Speed and peak memory of the full pipeline on large files.
//!
//! ```sh
//! cargo run --release --example large_file                  # 1M and 10M rows
//! cargo run --release --example large_file -- 50000000      # any row counts
//! cargo run --release --example large_file -- input.csv     # an existing file
//! cargo run --release --example large_file -- all 10000000  # every scenario
//! cargo run --release --example large_file -- deposits 10000000 hostile 1000000
//! cargo run --release --example large_file -- scrambled all 10000000
//! ```
//!
//! Row counts generate a seeded CSV file in the temp directory (deleted
//! afterwards), so results are comparable between runs. A scenario name
//! (`realistic`, the default, or the worst cases `deposits`, `disputes` and
//! `hostile`; see `tests/support/generator.rs`) applies to the row counts after
//! it, and `all` runs each count under every scenario. `scrambled` gives the
//! counts after it transaction IDs in pseudo-random rather than ascending
//! order. Each file is processed
//! once with `process`, reading from disk and discarding the output.
//!
//! Peak heap is measured exactly by a counting allocator and only covers
//! processing: generating the file isn't counted.

use std::{
    env,
    fs::{self, File},
    io::{self, BufRead, BufReader, BufWriter},
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Context, Result};

#[path = "../tests/support/generator.rs"]
mod generator;

use generator::{Config, Scenario};

const DEFAULT_ROWS: [usize; 2] = [1_000_000, 10_000_000];

fn main() -> Result<()> {
    let inputs = parse_args(env::args().skip(1));

    println!(
        "{:<10}  {:>12}  {:>9}  {:>8}  {:>10}  {:>8}  {:>10}",
        "scenario", "rows", "file", "time", "rows/s", "MB/s", "peak heap"
    );
    for input in inputs {
        let (path, rows, generated) = input.prepare()?;
        let result = measure(&path, rows);
        if generated {
            // Clean up even if measuring failed.
            let _ = fs::remove_file(&path);
        }
        println!("{:<10}  {}", input.label(), result?);
    }
    Ok(())
}

/// Row counts (under the latest scenario named before them), file paths, or
/// the default sizes if there are no counts or paths.
fn parse_args(args: impl Iterator<Item = String>) -> Vec<Input> {
    let mut scenarios = vec![Scenario::Realistic];
    let mut scrambled = false;
    let mut inputs = Vec::new();
    let config = |scenario, rows, scrambled| {
        let config = Config::rows(rows).scenario(scenario);
        Input::Generate(if scrambled {
            config.scrambled_ids()
        } else {
            config
        })
    };
    for arg in args {
        if arg == "scrambled" {
            scrambled = true;
        } else if arg == "all" {
            scenarios = Scenario::ALL.to_vec();
        } else if let Some(scenario) = Scenario::from_name(&arg) {
            scenarios = vec![scenario];
        } else if let Ok(rows) = arg.replace('_', "").parse() {
            inputs.extend(scenarios.iter().map(|&s| config(s, rows, scrambled)));
        } else {
            inputs.push(Input::File(PathBuf::from(arg)));
        }
    }
    if inputs.is_empty() {
        for rows in DEFAULT_ROWS {
            inputs.extend(scenarios.iter().map(|&s| config(s, rows, scrambled)));
        }
    }
    inputs
}

enum Input {
    Generate(Config),
    File(PathBuf),
}

impl Input {
    fn label(&self) -> String {
        match self {
            Self::Generate(config) if config.scrambled_ids => {
                format!("{}*", config.scenario.name())
            }
            Self::Generate(config) => config.scenario.name().to_string(),
            Self::File(_) => "file".to_string(),
        }
    }

    /// The file to measure, its data row count, and whether it was generated.
    fn prepare(&self) -> Result<(PathBuf, usize, bool)> {
        match self {
            Self::Generate(config) => {
                let (name, rows) = (config.scenario.name(), config.rows);
                let path = env::temp_dir().join(format!("toy-payments-{name}-{rows}.csv"));
                let file = File::create(&path)
                    .with_context(|| format!("couldn't create {}", path.display()))?;
                generator::write_csv(*config, BufWriter::new(file))
                    .context("couldn't write generated file")?;
                Ok((path, rows, true))
            }
            Self::File(path) => Ok((path.clone(), count_rows(path)?, false)),
        }
    }
}

/// Data rows in `path`, i.e. lines after the header.
fn count_rows(path: &Path) -> Result<usize> {
    let file = File::open(path).with_context(|| format!("couldn't open {}", path.display()))?;
    Ok(BufReader::new(file).lines().count().saturating_sub(1))
}

struct Measurement {
    rows: usize,
    bytes: u64,
    seconds: f64,
    peak_heap: usize,
}

fn measure(path: &Path, rows: usize) -> Result<Measurement> {
    let bytes = fs::metadata(path)?.len();
    let file = File::open(path).with_context(|| format!("couldn't open {}", path.display()))?;

    let baseline = counting::reset_peak();
    let start = Instant::now();
    toy_payments::process(file, io::sink())?;
    let seconds = start.elapsed().as_secs_f64();
    let peak_heap = counting::peak().saturating_sub(baseline);

    Ok(Measurement {
        rows,
        bytes,
        seconds,
        peak_heap,
    })
}

impl std::fmt::Display for Measurement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const MB: f64 = 1_000_000.0;
        write!(
            f,
            "{:>12}  {:>6.0} MB  {:>6.2} s  {:>8.2} M  {:>8.0}  {:>7.1} MB",
            self.rows,
            self.bytes as f64 / MB,
            self.seconds,
            self.rows as f64 / self.seconds / MB,
            self.bytes as f64 / self.seconds / MB,
            self.peak_heap as f64 / MB,
        )
    }
}

#[global_allocator]
static ALLOCATOR: counting::Counting = counting::Counting;

/// Wraps the system allocator to track live heap bytes and their peak.
#[allow(
    unsafe_code,
    reason = "a global allocator can only be written with unsafe. This one forwards every call \
              unchanged to the system allocator and only adds byte counting"
)]
mod counting {
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        sync::atomic::{AtomicUsize, Ordering::Relaxed},
    };

    static CURRENT: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);

    /// Starts a new peak from the current live heap, and returns it so the
    /// caller can subtract what was already allocated.
    pub fn reset_peak() -> usize {
        let current = CURRENT.load(Relaxed);
        PEAK.store(current, Relaxed);
        current
    }

    pub fn peak() -> usize {
        PEAK.load(Relaxed)
    }

    fn grew(bytes: usize) {
        let now = CURRENT.fetch_add(bytes, Relaxed) + bytes;
        PEAK.fetch_max(now, Relaxed);
    }

    fn shrank(bytes: usize) {
        CURRENT.fetch_sub(bytes, Relaxed);
    }

    pub struct Counting;

    // SAFETY: every method forwards to `System` with the caller's arguments
    // unchanged, so `System`'s guarantees carry over. Counting only touches
    // atomics.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let ptr = unsafe { System.alloc(layout) };
            if !ptr.is_null() {
                grew(layout.size());
            }
            ptr
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            let ptr = unsafe { System.alloc_zeroed(layout) };
            if !ptr.is_null() {
                grew(layout.size());
            }
            ptr
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) };
            shrank(layout.size());
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
            if !new_ptr.is_null() {
                if new_size > layout.size() {
                    grew(new_size - layout.size());
                } else {
                    shrank(layout.size() - new_size);
                }
            }
            new_ptr
        }
    }
}
