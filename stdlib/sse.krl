// Reusable SSE (Server-Sent Events) parser helper for AI/agent streaming.

pub struct SseEvent {
    event: string,
    data: string,
    id: string,
}

pub fun parse_event(raw: string) -> SseEvent ! {
    var ev_name = "message"
    var ev_data = ""
    var ev_id = ""
    let lines = try split(raw, "\n")
    for line in lines {
        let trimmed = trim(line)
        if trimmed == "" {
            continue
        }
        if starts_with(trimmed, "event:") {
            ev_name = trim(replace(trimmed, "event:", ""))
        } else if starts_with(trimmed, "data:") {
            let chunk = trim(replace(trimmed, "data:", ""))
            if ev_data == "" {
                ev_data = chunk
            } else {
                ev_data = f"{ev_data}\n{chunk}"
            }
        } else if starts_with(trimmed, "id:") {
            ev_id = trim(replace(trimmed, "id:", ""))
        }
    }
    return SseEvent {
        event: ev_name,
        data: ev_data,
        id: ev_id,
    }
}

pub fun is_done(ev: SseEvent) -> bool {
    return ev.data == "[DONE]"
}
