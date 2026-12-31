// Reusable bounded retry/backoff helper with deterministic jitter.
// Respects @limit(steps: ...) on every attempt and never retries @allow denials.

pub fun backoff_delay_ms(attempt: int, base_ms: int, max_ms: int, jitter_seed: int) -> int {
    var delay = base_ms
    var i = 0
    while i < attempt {
        if delay >= max_ms {
            delay = max_ms
            break
        }
        delay = delay * 2
        i = i + 1
    }
    if delay > max_ms {
        delay = max_ms
    }
    if delay <= 0 {
        return 0
    }
    var max_jitter = delay / 4
    if max_jitter <= 0 {
        max_jitter = 1
    }
    let mixed = ((attempt + 1) * 1103515245 + jitter_seed * 12345) % 2147483647
    var abs_mixed = mixed
    if abs_mixed < 0 {
        abs_mixed = 0 - abs_mixed
    }
    let jitter = abs_mixed % (max_jitter + 1)
    let total = delay + jitter
    if total > max_ms {
        return max_ms
    }
    return total
}

pub fun http_get_with_retry(
    url: string,
    max_attempts: int,
    base_ms: int,
    max_ms: int,
    jitter_seed: int
) -> string ! {
    if max_attempts <= 0 {
        fail "http_get_with_retry: max_attempts must be > 0"
    }
    var attempt = 0
    var last_err = "request failed"
    while attempt < max_attempts {
        let body = http_get(url) catch err {
            last_err = err
            if contains(err, "permission denied") {
                fail err
            }
            attempt = attempt + 1
            if attempt < max_attempts {
                let wait = backoff_delay_ms(attempt - 1, base_ms, max_ms, jitter_seed)
                if wait > 0 {
                    sleep(wait)
                }
            }
            continue
        }
        return body
    }
    fail f"http_get_with_retry failed after {max_attempts} attempts: {last_err}"
}

pub fun http_post_with_retry(
    url: string,
    body: string,
    headers: map[string, string],
    max_attempts: int,
    base_ms: int,
    max_ms: int,
    jitter_seed: int
) -> string ! {
    if max_attempts <= 0 {
        fail "http_post_with_retry: max_attempts must be > 0"
    }
    var attempt = 0
    var last_err = "request failed"
    while attempt < max_attempts {
        let resp = http_request_headers("POST", url, body, headers) catch err {
            last_err = err
            if contains(err, "permission denied") {
                fail err
            }
            attempt = attempt + 1
            if attempt < max_attempts {
                let wait = backoff_delay_ms(attempt - 1, base_ms, max_ms, jitter_seed)
                if wait > 0 {
                    sleep(wait)
                }
            }
            continue
        }
        return resp
    }
    fail f"http_post_with_retry failed after {max_attempts} attempts: {last_err}"
}
