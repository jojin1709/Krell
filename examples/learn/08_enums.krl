enum Light {
    Red
    Yellow
    Green
}

fun action(l: Light) -> string {
    match l {
        Light.Red => return "stop"
        Light.Yellow => return "slow down"
        Light.Green => return "go"
    }
    return "stop"
}

fun main() {
    say(action(Light.Red))
    say(action(Light.Green))
}
