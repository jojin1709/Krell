fun main() {
    let nums = [10, 20, 30]
    push(nums, 40)
    var total = 0
    for n in nums {
        total = total + n
    }
    say(f"len = {len(nums)}")
    say(f"total = {total}")
}
