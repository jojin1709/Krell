import "math.ks"
import "utils/strings.ks" as str

fun main() {
    let v = math.Vec2 { x: 2, y: 3 }
    let w = math.scale(v, 4)
    say(math.add(w.x, w.y))
    say(str.shout("ready"))
}
