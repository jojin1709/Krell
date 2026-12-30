// Streaming HTTP/SSE client test using deterministic mock_http (krell test only).
fun test_http_stream_mock_sse() -> ! {
    mock_reset()
    let url = "http://mock.krell.local/v1/stream"
    mock_http(url, "data: hello\r\n\r\ndata: world\n\ndata: [DONE]\n")
    let h = try http_stream_open("POST", url, "{\"prompt\":\"hi\"}")
    var count = 0
    while true {
        let line = try http_stream_next(h)
        if line == "" {
            break
        }
        if line == "data: hello\n" {
            count = count + 1
        }
        if line == "data: world\n" {
            count = count + 1
        }
        if line == "data: [DONE]\n" {
            count = count + 1
        }
    }
    http_stream_close(h)
    mock_reset()
    if count != 3 {
        fail f"expected 3 SSE data lines, got {count}"
    }
}

@allow(net: false)
fun test_http_stream_denied_by_allow() -> ! {
    let _h = http_stream_open("GET", "http://mock.krell.local/v1/stream", "") catch err {
        if !contains(err, "permission denied") {
            fail f"unexpected error: {err}"
        }
        return
    }
    fail "expected @allow(net: false) to deny http_stream_open"
}

fun main() -> ! {
    try test_http_stream_mock_sse()
    try test_http_stream_denied_by_allow()
    say("http_stream_test ok")
}
