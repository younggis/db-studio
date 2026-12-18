//! Zero-dependency parallel execution helper built on `std::thread::scope`.
//!
//! Avoids external threadpool build scripts and guarantees full Windows Server
//! 2012 R2 compatibility while saturating all available CPU cores for batch
//! coordinate shifts, raster blocks, and spatial index queries.

pub fn worker_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

/// Maps `items` in parallel using up to `worker_count()` scoped threads,
/// preserving exact input ordering. Falls back to sequential execution for
/// small slices to avoid thread spawn overhead.
pub fn par_map<T, R, F>(items: &[T], min_chunk_per_thread: usize, f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    let total = items.len();
    if total == 0 {
        return Vec::new();
    }
    let threads = worker_count().min(total / min_chunk_per_thread.max(1));
    if threads <= 1 {
        return items.iter().map(f).collect();
    }

    let chunk_size = total.div_ceil(threads);
    let mut chunk_results: Vec<Vec<R>> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(threads);
        for chunk in items.chunks(chunk_size) {
            let f_ref = &f;
            handles.push(s.spawn(move || {
                let mut out = Vec::with_capacity(chunk.len());
                for item in chunk {
                    out.push(f_ref(item));
                }
                out
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().expect("gis-core worker thread panicked"))
            .collect()
    });

    let mut result = Vec::with_capacity(total);
    for mut part in chunk_results.drain(..) {
        result.append(&mut part);
    }
    result
}

/// Fallible version of `par_map`, returning the first error encountered in order.
pub fn par_try_map<T, R, E, F>(
    items: &[T],
    min_chunk_per_thread: usize,
    f: F,
) -> Result<Vec<R>, E>
where
    T: Sync,
    R: Send,
    E: Send,
    F: Fn(&T) -> Result<R, E> + Sync,
{
    let total = items.len();
    if total == 0 {
        return Ok(Vec::new());
    }
    let threads = worker_count().min(total / min_chunk_per_thread.max(1));
    if threads <= 1 {
        return items.iter().map(f).collect();
    }

    let chunk_size = total.div_ceil(threads);
    let chunk_results: Vec<Result<Vec<R>, E>> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(threads);
        for chunk in items.chunks(chunk_size) {
            let f_ref = &f;
            handles.push(s.spawn(move || {
                let mut out = Vec::with_capacity(chunk.len());
                for item in chunk {
                    out.push(f_ref(item)?);
                }
                Ok(out)
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().expect("gis-core worker thread panicked"))
            .collect()
    });

    let mut result = Vec::with_capacity(total);
    for part in chunk_results {
        let mut vec = part?;
        result.append(&mut vec);
    }
    Ok(result)
}
