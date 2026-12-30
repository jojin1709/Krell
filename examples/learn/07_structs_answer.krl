struct Book {
    title: string,
    pages: int
}

fun main() {
    let b = Book { title: "Krell Guide", pages: 120 }
    b.pages = b.pages + 10
    say(f"{b.title}: {b.pages} pages")
}
