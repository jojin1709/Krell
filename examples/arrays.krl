fun sum_all(xs: [int]) -> int {
    var total = 0
    for x in xs {
        total = total + x
    }
    return total
}

fun main() {
    let nums = [10, 20, 30]
    nums[1] = 25
    push(nums, 40)

    say(len(nums))
    say(nums)
    say(sum_all(nums))

    let names: [string] = []
    push(names, "Ada")
    push(names, "Grace")
    for name in names {
        say(name)
    }
}
