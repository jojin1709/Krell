import "../stdlib/sse.krl" as sse
import "../stdlib/retry.krl" as retry

fun test_sse_parser() -> ! {
    let ev = try sse.parse_event("id: 42\nevent: token\ndata: hello\ndata: world\n")
    if ev.id != "42" || ev.event != "token" || ev.data != "hello\nworld" {
        fail f"unexpected sse event: {ev.id}/{ev.event}/{ev.data}"
    }
    let done = try sse.parse_event("data: [DONE]\n")
    if !sse.is_done(done) {
        fail "expected is_done(done) == true"
    }
}

fun test_headers_status_and_retry() -> ! {
    mock_reset()
    let url = "http://mock.krell.local/v1/chat"
    mock_http(url, "{\"ok\":true}")
    let hdrs = { "Authorization": "Bearer test-key", "Content-Type": "application/json" }
    let resp = try retry.http_post_with_retry(url, "{}", hdrs, 2, 1, 5, 7)
    let status = http_last_status()
    mock_reset()
    if resp != "{\"ok\":true}" || status != 200 {
        fail f"unexpected resp={resp} status={status}"
    }
}

@allow(net: false)
fun test_headers_respect_allow_net_false() -> ! {
    let hdrs = { "Authorization": "Bearer nope" }
    let _r = http_request_headers("POST", "http://mock.krell.local/v1/chat", "{}", hdrs) catch err {
        if !contains(err, "permission denied") {
            fail f"unexpected error: {err}"
        }
        return
    }
    fail "expected @allow(net: false) denial"
}

fun main() -> ! {
    try test_sse_parser()
    try test_headers_status_and_retry()
    try test_headers_respect_allow_net_false()
    say("stdlib_ai_agent_test ok")
}
