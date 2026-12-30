extern "C" fun strlen(s: string) -> int
extern "C" fun llabs(x: int) -> int
extern "C" fun fabs(x: float) -> float

fun main() {
    let n = strlen("hello krell")
    let a = llabs(-987654321)
    let f = fabs(-2.25)
    say(f"n={n} a={a} f={f}")
}
