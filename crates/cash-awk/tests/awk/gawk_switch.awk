# switch. The .out file is what gawk 5.4.2 writes.
function kind(x) {
    switch (x) {
    case 1:
        return "one"
    case "a":
        return "string"
    case /b+/:
        return "regex"
    case -2: { return "minus two" }
    # A comment between cases.
    default:
        return "other"
    }
}

function tail(x) {
    switch (x) { case 1: print "one"; break; default: print "tail" }
}

function find(a,    k) {
    for (k in a)
        switch (k) { case "x": return k; default: continue }
}

BEGIN {
    print kind(1), kind("1"), kind(1.0), kind("a"), kind("abb"), kind(-2), kind(), kind("")

    # Without a break a case runs into the next, the default in its place too.
    for (i = 0; i < 5; i++) {
        printf "%d:", i
        switch (i) {
        case 0: printf "a"
        case 1: printf "b"; break
        case 2: printf "c"
        default: printf "d"
        case 3: printf "e"
        }
        print ""
    }

    # break ends the switch, continue goes on with the loop around it.
    for (i = 0; i < 4; i++) {
        switch (i) { case 1: continue; case 2: break; default: print "x", i }
        print "after", i
    }
    i = 0
    while (i++ < 3) { switch (i) { case 2: continue } print "while", i }
    i = 0
    do switch (i) { case 0: print "zero"; continue; default: print "do", i } while (i++ < 2)
    switch (1) { case 1: a[1]; a[2]; for (k in a) break; print "in"; break; default: print "no" }
    b["q"]; b["x"]; print find(b), find(b)
    tail(1); tail(2)

    # A field that looks like a number is one against a number, a string against a string.
    $0 = "10.0 10 1e1"
    for (i = 1; i <= NF; i++)
        switch ($i) {
        case "10": print "string"; break
        case /e/: print "regex"; break
        default: print $i == 10
        }
    switch ($2) { case 10.0: print "number" }
    switch (x) { case "": print "empty" }
    switch (x) { case 0: print "zero" }
    switch ("abc") { case 0: print "wrong"; break; default: print "default" }
    IGNORECASE = 1
    switch ("ABC") { case "abc": print "folded" }

    switch (n++) { }
    switch (n++) {

    }
    print n
    switch (1)
    {
    case 2 :
    case 1 : switch (2) { default: print "inner" }
    }
    if (1) switch (2) { case 2: print "if" } else print "else"
    switch ("a:b") { case "a:b": print (1 ? "y" : "n") }
}
