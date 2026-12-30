@derive(json)
struct Address {
    city: string,
    pin: int
}

@derive(json)
struct User {
    name: string,
    age: int,
    active: bool,
    addr: Address
}

fun main() -> ! {
    let u = User {
        name: "Ada",
        age: 30,
        active: true,
        addr: Address { city: "Kochi", pin: 682001 }
    }
    let j = try u.to_json()
    let text = json_stringify(j)
    say(text)

    let parsed = try json_parse(text)
    let back = try User_from_json(parsed)
    say(f"{back.name} lives in {back.addr.city}")
}
