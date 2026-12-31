# typeof and @/re/. The .out file is what gawk 5.4.2 writes.
function type(p) { return typeof(p) }
function fill(p) { p[1] = 1 }
function locals(    l) { print typeof(l); l[1]; print typeof(l) }
function regex() { return @/x/ }
function nothing() { }

BEGIN {
    a[1] = 1
    print typeof(a), typeof(a[1]), typeof(1), typeof("a"), typeof(1 < 2), typeof(1 ""), typeof(/a/)
    print typeof(x), typeof(x); y = x; print typeof(y), typeof(x)
    print typeof(u[1]), length(u), typeof(u[1]), type(u[2])
    print type(z), typeof(z); fill(z); print type(z), typeof(z)
    locals()
    print typeof(nothing()), typeof($0), typeof($1), typeof(NF)

    $0 = "10 a 0x1"
    print typeof($1), typeof($2), typeof($3), typeof($4), typeof($0), typeof($(NF + 1))
    $1 = 5; $2 = "3"; print typeof($1), typeof($2)
    print typeof(1 ? 5 : $3), typeof(0 ? 5 : $3), typeof(($1))
    split("1 b", p); print typeof(p[1]), typeof(p[2])

    r = @/a\.b+/
    print typeof(r), r, length(r), typeof(r ""), typeof(regex()), type(@/x/)
    print "a.bb" ~ r, "axb" ~ r, "ab" ~ @/B/, "ab" !~ @/b/
    s = "a.b-a.bb"; print gsub(r, "[&]", s), s, split("1a.b2", p, r), match("xa.b", r)
}
