"""Sample server RSS while benchmark client operations run in other threads."""
import concurrent.futures
import time


def sample_until(done, sample_rss):
    count = 0
    peak = 0
    while True:
        peak = max(peak, sample_rss())
        count += 1
        if done():
            return {"rss_samples": count, "highest_sample_bytes": peak}
        time.sleep(0.005)


def measure_operation(call, sample_rss):
    with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
        start = time.monotonic()
        future = pool.submit(call)
        readings = sample_until(future.done, sample_rss)
        future.result()
    return {**readings, "elapsed_seconds": round(time.monotonic() - start, 3)}
