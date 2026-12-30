fun fast_task() {
    sleep(5)
    say("fast")
}

fun slow_task() {
    sleep(40)
    say("slow")
}

fun main() -> ! {
    scope(fun() {
        let t = spawn(slow_task)
        let early = join_timeout(t, 5) or false
        say(f"early={early}")
    })
    let w = race(slow_task, fast_task)
    say(f"winner={w}")
}
