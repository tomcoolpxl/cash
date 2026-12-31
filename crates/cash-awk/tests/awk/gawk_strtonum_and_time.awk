# strtonum, strftime, mktime and systime. The .out file is what gawk 5.4.2 writes.
function times(date,    dst) {
    printf "%s:", date
    printf " %d", mktime(date)
    for (dst = -1; dst <= 1; dst++) printf " %d", mktime(date " " dst)
    print ""
}

BEGIN {
    n = split("0x11 0X1f 011 0128 0179 017abc 08.5 011.5 011e2 00 0 0x 0xg 0x1p3 0x1.8p3 0x.8p1 " \
        "0x1p-1 0x1p -0x11 -011 +5 12abc abc 1e3 .5 0777777777777777777777777 0xffffffffffffffff", s)
    for (i = 1; i <= n; i++) printf "%s=%s ", s[i], strtonum(s[i] "")
    print ""
    print strtonum(" 0x11"), strtonum("\t011"), strtonum("0x11 "), strtonum("011 "), strtonum("")
    print strtonum(17), strtonum(1.5), strtonum(x), strtonum("+inf")
    # Input that is a number already is not octal.
    $0 = "011 0x11"; print strtonum($1), strtonum($1 ""), strtonum($2)

    ENVIRON["TZ"] = "UTC0"
    print strftime("%Y-%m-%d %H:%M:%S %Z %z|%j|%U|%V|%G|%u|%w|%e|%k|%l|%I|%s|%D|%F|%T|%R|%y|%C|%h|%B|%A|%%", 1700000000)
    print strftime("%s", 1.9), strftime("%s", -1.9), strftime("%S", "12abc"), strftime("%F", -1)
    print "[" strftime("", 0) "][" strftime("a%", 0) "][" strftime("%", 0) "][" strftime("a%Q", 0) "]"
    print "[" strftime("%F", 1e18) "][" strftime(5, 0) "][" strftime("é%Yé", 0) "]"
    print strftime() ~ /^[A-Z][a-z][a-z] [A-Z][a-z][a-z] [ 0-9][0-9] ..:..:.. UTC [0-9]+$/
    print mktime("1970 1 1 0 0 0"), mktime("1969 12 31 23 59 58"), mktime("2000 02 30 25 61 -61")
    print mktime("2000 13 1 0 0 0"), mktime("2000 0 -5 0 0 0"), mktime("1900 1 1 0 0 0"), mktime("99999 1 1 0 0 0")
    print mktime("2000 1 1 0 0"), mktime(""), mktime("abc"), mktime("2024:1:1:0:0:0"), mktime(2000)
    print mktime("2000 1 1 0 0 0x"), mktime("2000 1 1 0 0 0.5"), mktime("2000 1.5 1 0 0 0"), mktime(" +2000\t1\n1 0 0 0 ")
    print mktime("2000 1 1 0 0 0 1"), mktime("2000 1 1 0 0 0 1", 1)

    ENVIRON["TZ"] = "CET-1CEST,M3.5.0,M10.5.0/3"
    print strftime("%H %Z %z", 1720000000), strftime("%H %Z %z", 1700000000)
    print strftime("%H %Z %z", 1720000000, 1), strftime("%H", 1720000000, 0), strftime("%H", 1720000000, "x")
    # Summer, winter, the hour the clocks skip and the one they show twice; then each as told.
    times("2024 7 1 0 0 0")
    times("2024 1 1 0 0 0")
    times("2024 3 31 2 30 0")
    times("2024 10 27 2 30 0")
    print mktime("2024 7 1 0 0 0", 1)
    ENVIRON["TZ"] = "AEST-10AEDT,M10.1.0,M4.1.0/3"
    times("2024 1 1 0 0 0")
    times("2024 7 1 0 0 0")

    print (systime() > 1700000000), (systime() == int(systime())), typeof(systime()), typeof(strftime("%Y", 0))
}
