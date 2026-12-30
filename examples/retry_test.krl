import "retry/retry.krl" as retry

fun test_backoff_bounds_and_determinism() -> ! {
    let d0 = retry.backoff_delay_ms(0, 10, 50, 7)
    let d1 = retry.backoff_delay_ms(1, 10, 50, 7)
    let d5 = retry.backoff_delay_ms(5, 10, 50, 7)
    let d0_again = retry.backoff_delay_ms(0, 10, 50, 7)
    if d0 != d0_again {
        fail "backoff_delay_ms must be deterministic for the same seed"
    }
    if d0 < 10 || d0 > 50 {
        fail f"d0 out of bounds: {d0}"
    }
    if d1 < 20 || d1 > 50 {
        fail f"d1 out of bounds: {d1}"
    }
    if d5 != 50 {
        fail f"d5 should clamp to max_ms=50, got {d5}"
    }
}

fun test_http_get_with_retry_mock_ok() -> ! {
    mock_reset()
    let url = "http://mock.krell.local/retry"
    mock_http(url, "ok-from-mock")
    let body = try retry.http_get_with_retry(url, 3, 1, 5, 42)
    mock_reset()
    if body != "ok-from-mock" {
        fail f"unexpected body: {body}"
    }
}

@allow(net: false)
fun test_http_get_with_retry_does_not_bypass_allow() -> ! {
    let _body = retry.http_get_with_retry("http://mock.krell.local/retry", 3, 1, 5, 42) catch err {
        if !contains(err, "permission denied") {
            fail f"unexpected error: {err}"
        }
        return
    }
    fail "expected @allow(net: false) denial"
}

@limit(steps: 2000)
fun main() -> ! {
    try test_backoff_bounds_and_determinism()
    try test_http_get_with_retry_mock_ok()
    try test_http_get_with_retry_does_not_bypass_allow()
    say("retry_test ok")
}
