enum Day {
    Mon
    Fri
    Sun
}

fun mood(d: Day) -> string {
    match d {
        Day.Mon => return "start"
        Day.Fri => return "almost"
        Day.Sun => return "rest"
    }
    return "start"
}

fun main() {
    say(mood(Day.Fri))
    say(mood(Day.Sun))
}
