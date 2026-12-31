# FPAT and FIELDWIDTHS. The .out file is what gawk 5.4.2 writes.
function show(text,    i) {
    $0 = text
    printf "%d", NF
    for (i = 1; i <= NF; i++) printf "|%s", $i
    print ""
}

BEGIN {
    print "[" FPAT "] [" FIELDWIDTHS "]"

    FPAT = "([^,]*)|(\"([^\"]|\"\")+\")"
    show("a,\"b,\"\"c\"\"\",d,")
    show("")
    FPAT = "b*"; show("abbbcb"); show("aaa")
    FPAT = "[^,]*"; show("a,,b,")
    FPAT = ""; show("abc")
    FPAT = "^a"; show("aaa"); show("baa"); show("aba")
    FPAT = "\\<[a-z]"; show("ab cd")
    FPAT = "\\Bb"; show("abb b")
    FPAT = "x*$"; show("axx"); show("ab")
    FPAT = "."; show("héé")
    FPAT = @/[0-9]+/; show("a10b20")

    # A field and NF assigned afterwards.
    FPAT = "[a-z]+"; OFS = "-"
    $0 = "ab1cd2"; $2 = "X"; print; NF = 4; print; NF = 1; print
    OFS = " "

    # It holds from the next split on, and IGNORECASE as it was at the assignment.
    $0 = "a b"; FPAT = "[^ ]"; FPAT = "b"; print NF; $0 = $0; print NF
    IGNORECASE = 1; FPAT = "[a-z]+"; IGNORECASE = 0; show("Ab1cD")
    FPAT = "[a-z]+"; IGNORECASE = 1; show("Ab1cD"); IGNORECASE = 0

    # The last one assigned decides; split() goes by FS all the same.
    FS = ","; show("a b,c")
    FIELDWIDTHS = "1 1"; show("a b,c")
    print split("a,b c", parts), parts[2]
    print split(" a1 ", parts, FS)
    FPAT = "[a-z]"; show("a b,c")
    FS = FS; show("a b,c")

    FIELDWIDTHS = "2 1:3 2:1"
    show("abcdefgh"); show("abc"); show("ab"); show("abcde"); show("")
    FIELDWIDTHS = " 1\t2:* "; show("abcdef"); show("abc"); show("a")
    FIELDWIDTHS = "2 1"; show("éàü"); show("abcdef")
    FIELDWIDTHS = "+2 *"; show("abc")
    FIELDWIDTHS = 3; show("abcd")
    FIELDWIDTHS = ""; show("abc")
}
